// E2E for the Insights dashboard against the REAL stack: the ledgeline engine
// serving fixtures/sample.journal on :5099 (playwright.config.ts webServer) with
// the built SPA in front. Same pinned clock + localStorage seeding as the other
// suites.
//
// At the pinned clock (2026-07-08) the default "Year over year" preset resolves
// to the 24 complete months 2024-07-01 … 2026-06-30, which the engine splits on
// the calendar boundary into two clean 12-month halves:
//   previous 2024-07-01 … 2025-06-30, current 2025-07-01 … 2026-06-30.
//
// Fixture facts for that split, verified against the live /api/insights response
// and hledger. The dashboard opens in $, the books' main money:
//   - revenue      $68,007.50 (prev $64,843.75, +4.9%)
//   - expenses     $50,114.55; `hledger bal expenses -b 2025-07-01 -e 2026-07-01
//     --value=then,$ --infer-market-prices`, including the $3,500.00 car
//     depreciation and $660.64 of expenses:subscriptions. As recorded,
//     $49,069.49 and 933,25 EUR.
//   - cash balance $50,310.99 (`hledger bal type:C -e 2026-07-01 -X $
//     --infer-market-prices`)
//   - cost of living $32,594.55 over 12 months = $2,716.21/mo — i.e. expenses
//     MINUS the default tax exclusion (federal $13,800 + state $3,720)
//   - biggest expense changes are LEAF accounts only (no parent rollups)
//   - movers: AAPL +58.6%, VTI +31.0% (windowed over the current half)
//   - top transactions: the $5,660 Acme Corp salary deposits

import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

test("insights: is the default reports tab and renders the core metric boxes", async ({page}) => {
    await page.goto("/reports");

    // Insights is the landing tab — no ?tab= needed.
    await expect(page.getByRole("tab", {name: "Insights"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("insights-dashboard")).toBeVisible();

    // The comparison window is stated as current-vs-previous halves.
    await expect(page.getByTestId("insights-dashboard")).toContainText("2025-07-01");
    await expect(page.getByTestId("insights-dashboard")).toContainText("2026-06-30");
    await expect(page.getByTestId("insights-dashboard")).toContainText("2024-07-01");

    // Boxes 1-3 headline figures.
    await expect(page.getByTestId("insights-box-revenue-big")).toHaveText("$68,007.50");
    await expect(page.getByTestId("insights-box-expenses-big")).toHaveText("$50,114.55");
    await expect(page.getByTestId("insights-box-networth")).toBeVisible();

    // Box 4: cost of living is the monthly average EXCLUDING taxes, so it is well
    // below the raw monthly expense rate ($50,114.55 / 12 = $4,176).
    await expect(page.getByTestId("insights-box-costofliving-big")).toHaveText("$2,716.21");

    // Box 6: cash balance at the end of the current period.
    await expect(page.getByTestId("insights-box-cash-big")).toHaveText("$50,310.99");

    // Revenue rose, so its delta line is the "good" (success) colour with a percent.
    const revenueDelta = page.getByTestId("insights-box-revenue").locator(".text-success");
    await expect(revenueDelta).toContainText("4.9%");
});

// sample.journal is a household (no `kpi:` anywhere), so the startup
// section never appears and none of today's boxes hide. Waiting for the
// /api/saas answer first is what makes the absence checks mean something:
// before it lands, the section is absent on every journal.
test("insights: a household journal shows no startup section and keeps Net Worth and Investment Performance", async ({page}) => {
    const saas = page.waitForResponse((response) => new URL(response.url()).pathname === "/api/saas" && response.ok());
    await page.goto("/reports");
    await saas;
    await expect(page.getByTestId("insights-box-revenue-big")).toHaveText("$68,007.50");

    await expect(page.getByTestId("insights-box-networth")).toBeVisible();
    await expect(page.getByTestId("insights-box-investment")).toBeVisible();
    await expect(page.getByTestId("insights-box-movers")).toBeVisible();
    await expect(page.getByTestId("insights-box-runway")).toHaveCount(0);
    await expect(page.getByTestId("startup-metrics")).toHaveCount(0);
    await expect(page.getByTestId("startup-error")).toHaveCount(0);
    // No recurring revenue, so no startup export either.
    await expect(page.getByRole("button", {name: "Export startup metrics as xlsx"})).toHaveCount(0);
});

test("insights: list boxes rank leaf accounts, movers, and top transactions", async ({page}) => {
    await page.goto("/reports");

    // Boxes 7 & 9: leaf accounts only — a parent rollup like "expenses:taxes"
    // must never appear alongside its children.
    const expenseChanges = page.getByTestId("insights-box-expensechanges");
    await expect(expenseChanges).toContainText("rent");
    await expect(expenseChanges).toContainText("federal");
    const revenueChanges = page.getByTestId("insights-box-revenuechanges");
    await expect(revenueChanges).toContainText("salary");

    // Box 8: both priced holdings moved up over the current half.
    const movers = page.getByTestId("insights-box-movers");
    await expect(movers).toContainText("AAPL");
    await expect(movers).toContainText("VTI");

    // Box 10: the largest transactions by money moved are the salary deposits.
    const topTxns = page.getByTestId("insights-box-toptxns");
    await expect(topTxns).toContainText("Acme Corp");
    await expect(topTxns).toContainText("$5,660.00");
});

// Box 11 over the default split (current 2025-07-01 … 2026-06-30), verified
// against the live /api/insights response: rent leads ($22,425.00, prev
// $21,600.00), Costco $866.50 against $845.71. In $, as the dashboard opens,
// each euro bill counts at its date's price, so Hotel Adlon is new at $715.95;
// as recorded the lists count dollars, and the euro bills are named under the
// period line instead (`hledger reg desc:'Hotel Adlon' expenses --value=then,$ --infer-market-prices`).
// Card payments (Chase), the paycheck (Acme Corp) and the car's depreciation
// (no cash or card moved) never appear.
test("insights: top payees rank this period's spending and open the journal by keyboard", async ({page}) => {
    await page.goto("/reports");

    const box = page.getByTestId("insights-box-toppayees");
    const rows = box.getByTestId("top-payee-row");
    await expect(rows).toHaveCount(10);
    await expect(rows.first()).toContainText("Oakview Properties");
    await expect(rows.first()).toContainText("$22,425.00");
    await expect(rows.first()).toContainText("prev $21,600.00");
    await expect(rows.first()).toContainText("▲ $825.00 (3.8%)");

    await expect(box).not.toContainText("Chase");
    await expect(box).not.toContainText("Acme Corp");
    await expect(box).not.toContainText("depreciation");

    // Keyboard: focus the row's link and press Enter.
    const costco = box.getByRole("link", {name: /Costco/});
    await expect(costco).toContainText("$866.50");
    await costco.focus();
    await page.keyboard.press("Enter");

    // Lands on the journal, searching that payee over the current period.
    await expect(page).toHaveURL(/[?&]q=Costco/);
    await expect(page).toHaveURL(/[?&]from=2025-07-01/);
    await expect(page).toHaveURL(/[?&]to=2026-06-30/);
    await expect(page.getByLabel("Search transactions")).toHaveValue("Costco");
});

test("insights: opens in $ with the euro bills at their dates' prices, and as recorded names them instead", async ({page}) => {
    await page.goto("/reports");
    const box = page.getByTestId("insights-box-toppayees");
    await expect(box.getByTestId("top-payee-row").first()).toContainText("Oakview Properties");
    await expect(page.getByTestId("commodities-label")).toHaveText("In $");

    // Never seen before this period: "new", no invented percent.
    const hotel = box.getByTestId("top-payee-row").filter({hasText: "Hotel Adlon"});
    await expect(hotel).toContainText("$715.95");
    await expect(hotel).toContainText("new");
    await expect(hotel).not.toContainText("%");
    await expect(page.getByTestId("insights-not-shown")).toHaveCount(0);
    // Expenses now count the euros too, each bill at its date's price:
    // `hledger is -b 2025-07-01 -e 2026-07-01 --value=then,$ --infer-market-prices`.
    await expect(page.getByTestId("insights-box-expenses-big")).toHaveText("$50,114.55");

    // As recorded the euro bills are not in a dollar list, and are named. The
    // URL says so, which is not the same as saying nothing.
    await page.getByTestId("insights-commodities").getByTestId("commodities").locator("summary").click();
    await page.getByTestId("commodities-show-in-recorded").check();
    await expect(page.getByTestId("commodities-label")).toHaveText("As recorded");
    await expect(page).toHaveURL(/[?&]show=recorded/);
    await expect(page.getByTestId("insights-box-expenses-big")).toHaveText("$49,069.49");
    await expect(box).not.toContainText("Hotel Adlon");
    await expect(page.getByTestId("insights-not-shown")).toContainText("Not shown: EUR");

    // Back to $, so the remembered choice reads as the default to other tests.
    await page.getByTestId("commodities-show-in-$").check();
    await expect(page.getByTestId("insights-box-expenses-big")).toHaveText("$50,114.55");
});

test("insights: change lists rank by money moved and hide categories with no prior history", async ({page}) => {
    await page.goto("/reports");

    const expenseChanges = page.getByTestId("insights-box-expensechanges");
    // Ranked by SIZE OF THE MOVE, so federal tax (+$1,200) leads rent (+$825) —
    // and a category with no previous-period activity is never listed at all.
    const rows = expenseChanges.locator("li");
    await expect(rows.first()).toContainText("federal");
    await expect(expenseChanges).not.toContainText("new");

    // Revenue: salary (+$3,120) outranks dividends (+$43.75) despite dividends
    // having the larger percentage change (+100%).
    const revenueRows = page.getByTestId("insights-box-revenuechanges").locator("li");
    await expect(revenueRows.first()).toContainText("salary");
});

test("insights: a span with no prior activity says so instead of showing nothing", async ({page}) => {
    // Both halves predate the fixture journal entirely (it starts 2024-07).
    await page.goto("/reports?tab=insights&istart=2020-01-01&iend=2021-12-31");

    await expect(page.getByTestId("insights-box-expensechanges")).toContainText("Not enough history");
    await expect(page.getByTestId("insights-box-revenuechanges")).toContainText("Not enough history");
});

test("insights: changing the preset refetches and round-trips through the URL", async ({page}) => {
    await page.goto("/reports");
    await expect(page.getByTestId("insights-box-revenue-big")).toHaveText("$68,007.50");

    // Month over month: a 2-month span split into two 1-month halves.
    await page.getByLabel("Comparison preset").selectOption("mom");
    await expect(page.getByTestId("insights-dashboard")).toContainText("2026-06-01");

    // The span lives in the URL (debounced replaceState), so a reload reproduces it.
    await expect(page).toHaveURL(/istart=2026-05-01/);
    await expect(page).toHaveURL(/iend=2026-06-30/);
});

test("insights: switching to another tab still renders that report", async ({page}) => {
    await page.goto("/reports");
    await expect(page.getByTestId("insights-dashboard")).toBeVisible();

    await page.getByRole("tab", {name: "Balance Sheet"}).click();
    await expect(page.getByTestId("insights-dashboard")).toHaveCount(0);
    // The grouped balance sheet takes over: three boxes, groups collapsed, each
    // box's total in a `<tfoot>` row header. Account names are NOT visible yet —
    // they are behind the disclosures.
    await expect(page.getByTestId("balance-sheet")).toBeVisible();
    const assets = page.getByTestId("bs-section-assets");
    await expect(assets).toBeVisible();
    // Scoped to the box: the summary and the tie-out below carry "Total Assets"
    // too, so the bare role locator matches three rows and fails strict mode.
    await expect(assets.getByRole("rowheader", {name: "Total Assets"})).toBeVisible();
});
