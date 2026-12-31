// E2E smoke against the REAL stack: hledger-web serving
// fixtures/sample.journal on :5099 (see playwright.config.ts webServer) with
// the built SPA in front of it.
//
// Fixture facts, verified against hledger 1.52 CLI, and
// re-verified after adding the home, the car, the mortgage and the
// depreciation entries to sample.journal, and again after the docs upgrade
// added the `~` budget rules and the expenses:subscriptions charges (Netflix,
// Spotify, iCloud+, Amazon Prime, Ironworks Gym) — every figure below INCLUDES
// them:
//   - 280 transactions total; 37 fall in the last-90 window 2026-04-10..2026-07-08
//     at the pinned clock (journal spans 2024-07-01..2026-07-04)
//   - `hledger bal expenses -b 2026-04-10 -e 2026-07-09` → $15,118.03 (+ 228,75 EUR);
//     the footer shows the negated primary-commodity net, $-15,118.03 (the window
//     contains the 2026-06-30 $3,500.00 vehicle depreciation)
//   - deepest account is 4 segments (assets:broker:taxable:vti) → depth-slider max 4
//     (the slider is on cf/nw and on the Budget tab; BOTH statements dropped it
//     and ask the engine for an unclamped report)
//   - `hledger is -V -b 2026-01-01 -e 2027-01-01 --depth 2`: the P&L tab is
//     GROUPED and, like the Balance Sheet, opens in $, the books' main money:
//     the Commodities control changes it. Its default range is the calendar year.
//     In $ (`hledger is --value=then,$ --infer-market-prices`, each posting
//     valued on its own date): Revenue $34,010.00, Expenses $28,822.50, Net
//     $5,187.50. As recorded, Expenses are $28,559.44 and 228,75 EUR.
//     Expenses INCLUDE depreciation: `expenses:depreciation` is a declared
//     expense account, so the engine's P&L counts the write-down ($3,500.00 in
//     2026, $4,000.00 in 2025). A figure $3,500/$4,000 lower is the stale
//     older number — do not "correct" the assertions to it. Its prior
//     column is the previous equal-length window, which for a full calendar
//     year is the previous calendar year: 2025 reads, in $, $66,428.75 /
//     $49,349.2250 / $17,079.5250, shown rounded half away from zero as
//     $49,349.23 / $17,079.53 (hledger prints the half-even .22 / .52).
//   - `hledger bs -X $ --infer-market-prices -e 2026-07-09` (CLI -e is
//     exclusive ≙ our asOf 2026-07-08): the Balance Sheet tab In $ reads
//     Total Assets $547,858.62 (GLD and TSLA valued at the prices their
//     costs imply, which `-V` alone leaves unpriced), Liabilities
//     $337,546.92, net worth $210,311.70 — the home ($468,000.00), car
//     ($20,500.00 net of accumulated depreciation) and $336,000.00 mortgage
//     all included. As recorded (`hledger bs`, `show=recorded`) the dollar
//     column alone reads $68,278.56, with the stocks, EUR and HOME left as raw
//     commodity balances.
//   - 6 deliberate problem records: pending txn, expenses:unknown, empty description,
//     GLD missing basis, GLD unpriced, TSLA negative shares
//
// The clock is pinned to 2026-07-08 so the last-90 default preset, the reports
// default as-of date, and the future-date check stay glued to those facts.

import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW); // Date is fake, timers keep running (URL-sync debounce, polling)
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

test("journal: last-90 default preset filters, all-time shows the full journal", async ({page}) => {
    await page.goto("/");

    // Default preset is "last 90 days" (defaultFilter → last90); at the pinned
    // clock that's 2026-04-10 … 2026-07-08. The table is virtualized (row count
    // is viewport-bound), so the TotalsFooter is the source of truth for counts.
    const footer = page.locator("footer");
    await expect(footer).toContainText("37 transactions");
    await expect(footer).toContainText("2026-04-10 – 2026-07-08");
    await expect(page.locator("tbody tr").first()).toBeVisible();

    await page.locator("summary").filter({hasText: "Last 90 days"}).click();
    await page.getByRole("button", {name: "All time"}).click();
    await expect(footer).toContainText("280 transactions");
    await expect(footer).toContainText("all dates");
});

test("journal: selecting the expenses subtree nets the totals footer", async ({page}) => {
    await page.goto("/");

    const footer = page.locator("footer");
    await expect(footer).toContainText("37 transactions"); // journal loaded, last-90 filter active

    await page.locator("summary").filter({hasText: "Accounts"}).click();
    await page.getByRole("checkbox", {name: "expenses", exact: true}).check();

    // Visible Journal Total = net of the selected expenses postings over the
    // last-90 window, shown negative (money spent). The footer reports the primary
    // (most-used) commodity only — $ here — verified vs
    // `hledger bal expenses -b 2026-04-10 -e 2026-07-09` ($15,118.03 — it includes
    // the 2026-06-30 vehicle depreciation).
    await expect(footer).toContainText("$-15,118.03");
});

test("journal: insights depth slider starts at the default, not browser-clamped (regression)", async ({page}) => {
    await page.goto("/");

    // The insights panel mounts before the journal finishes loading, when the max
    // account depth is still 1; the browser clamps the range input to that max.
    // Once the real accounts arrive (fixture's deepest is 4) the slider must
    // re-apply its default (2) rather than stay stuck at 1.
    const slider = page.locator('input[aria-label="Account depth"]');
    await expect(slider).toHaveAttribute("max", "4"); // real max loaded, not the initial 1
    await expect(slider).toHaveValue("2"); // default depth, matching the chart
});

test("reports: balance sheet shows known fixture numbers", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Reports"}).click();
    // Reports opens on the Insights dashboard, so select the balance sheet first.
    await page.getByRole("tab", {name: "Balance Sheet"}).click();

    // Default balance-sheet params with the pinned clock: asOf 2026-07-08, no
    // depth clamp, in the books' main money. The Commodities control says so,
    // and `c` opens it from the keyboard: Space on As recorded lists the stocks
    // and the house as they are, Space on In $ converts them again, and Escape
    // closes it. The URL tells the three apart.
    const commodities = page.getByTestId("commodities-label");
    await expect(commodities).toHaveText("In $");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08$/);
    await page.keyboard.press("c");
    await expect(page.getByTestId("commodities-show-in-$")).toBeFocused();
    await page.getByTestId("commodities-show-in-recorded").focus();
    await page.keyboard.press("Space");
    await expect(commodities).toHaveText("As recorded");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08&show=recorded$/);
    await expect(page.getByTestId("bs-section-assets").locator("tfoot")).toContainText("HOME");
    await page.getByTestId("commodities-show-in-$").focus();
    await page.keyboard.press("Space");
    await expect(commodities).toHaveText("In $");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("commodities")).not.toHaveAttribute("open");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08&in=%24$/);

    // In $, these are `hledger bs -X $ --infer-market-prices`'s numbers, not
    // `hledger bs`'s. Verified against hledger 2.0.99:
    //   bal assets -X $ --infer-market-prices -e 2026-07-09 → $547,858.62
    //   liabilities                   → $337546.92
    // The six figures are the home ($468,000.00 at its 2026-06-30 price)
    // and car ($20,500.00), against the $336,000.00 mortgage that bought them.
    // Scoped to each box: "Total Assets" is deliberately repeated in the summary
    // and the tie-out below, so an unscoped locator is a strict-mode violation.
    await expect(page.getByTestId("bs-section-assets").locator("tr", {has: page.locator('th:text-is("Total Assets")')})).toContainText("$547,858.62");
    await expect(page.getByTestId("bs-section-liabilities").locator("tr", {has: page.locator('th:text-is("Total Liabilities")')})).toContainText("$337,546.92");

    // The tie-out: liabilities + equity must come back to total assets, and that
    // pair — not net worth — carries the verdict.
    const tieOut = page.getByTestId("bs-tie-out");
    await expect(page.getByTestId("bs-summary")).toContainText("Liabilities + Equity");
    await expect(tieOut).toContainText("$547,858.62");
    await expect(tieOut).toContainText("Balanced");

    // Total equity = assets − liabilities = $210,311.70, as hledger prints it.
    // `formatDec` rounds half AWAY FROM ZERO everywhere in this app, where
    // hledger rounds half to even, so on a half-cent the two can differ by a
    // cent, as a display convention, not a disagreement.
    // There is no separate net-worth line: it would repeat this figure.
    await expect(page.getByTestId("bs-summary").getByRole("row", {name: /Total Equity/})).toContainText("$210,311.70");
    await expect(page.getByTestId("bs-net-worth")).toHaveCount(0);

    // GLD and TSLA have no `P` directive, so they are valued at the prices
    // their costs imply. Such a price is only as current as the purchase, so
    // the banner names both, and nothing is left unpriced.
    await expect(page.getByTestId("from-costs-notice")).toContainText("GLD");
    await expect(page.getByTestId("from-costs-notice")).toContainText("TSLA");
    await expect(page.getByTestId("unpriced-warning")).toHaveCount(0);

    // The journal balances, so the check line stays off the screen entirely.
    await expect(page.getByTestId("bs-check")).toHaveCount(0);

    // No depth slider on this tab: groups are the reading and the accounts under
    // one are a drill-down, so the clamp had nothing left to say. It is on the
    // tabs whose tables it does move — the P&L again, whose
    // outline rows it folds — and on Cash Flow.
    const depthSlider = page.locator('input[aria-label="Account depth"]');
    await expect(depthSlider).toHaveCount(0);
    await page.getByRole("tab", {name: "P&L"}).click();
    await expect(depthSlider).toHaveCount(1);
    await page.getByRole("tab", {name: "Cash Flow"}).click();
    await expect(depthSlider).toHaveCount(1);
});

test("reports: P&L shows grouped boxes with known fixture numbers", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Reports"}).click();
    await page.getByRole("tab", {name: "P&L"}).click();

    // Default P&L params with the pinned clock: the calendar year 2026, in $,
    // the books' main money, each posting valued on its own date. Verified
    // against hledger 2.0.99,
    // `is --value=then,$ --infer-market-prices -b 2026-01-01 -e 2027-01-01 --depth 2`.
    await expect(page.getByTestId("commodities-label")).toHaveText("In $");
    const revenue = page.getByTestId("is-section-revenue");
    const expenses = page.getByTestId("is-section-opex");
    await expect(revenue.locator("tfoot")).toContainText("$34,010.00");
    await expect(expenses.locator("tfoot")).toContainText("$28,822.50");

    // The complaint this redesign fixes: $34,010.00 appeared as an `income`
    // roll-up row, then again under each account, then again as "Total
    // Revenues". The section total now lives ONLY in the footer — the body
    // holds group lines, and no group is the whole section.
    await expect(revenue.locator("tbody")).not.toContainText("$34,010.00");
    await expect(revenue.locator("tbody")).toContainText("$33,960.00"); // Salary, the group line

    // The adaptive shape: an untagged personal journal earns no rung of the
    // GAAP ladder and no empty boxes.
    await expect(page.getByTestId("is-section-cogs")).toHaveCount(0);
    await expect(page.getByTestId("is-subtotal-grossProfit")).toHaveCount(0);
    await expect(page.getByTestId("is-subtotal-ebitda")).toHaveCount(0);
    // …and `opex` is titled plain "Expenses", not "Operating expenses".
    await expect(expenses.getByRole("heading", {name: "Expenses"})).toBeVisible();

    // The prior column: the previous equal-length window, which for a full
    // calendar year is the previous calendar year (hledger `-b 2025-01-01
    // -e 2026-01-01`, in $ as above → $66,428.75 / $49,349.2250, which the
    // screen rounds half away from zero to $49,349.23).
    await expect(revenue.locator("tfoot")).toContainText("$66,428.75");
    await expect(expenses.locator("tfoot")).toContainText("$49,349.23");

    // % change against that prior year, from the exact Decs (this replaced
    // "% of revenue"): (34,010.00 − 66,428.75) / 66,428.75 = −48.80% → -48.8%,
    // (28,822.50 − 49,349.22) / 49,349.22 = −41.59% → -41.6%.
    await expect(revenue.locator("thead")).toContainText("% change");
    await expect(page.getByTestId("income-statement")).not.toContainText("% of revenue");
    await expect(revenue.locator("tfoot")).toContainText("-48.8%");
    await expect(expenses.locator("tfoot")).toContainText("-41.6%");

    // The summary below the boxes is net income and NOTHING else. A condensed
    // "Total Revenue / Less: Expenses / …" table stood there and was removed:
    // every figure in it was already a box footer directly above, which is the
    // duplicate-total complaint this redesign exists to fix, one panel down.
    const net = page.getByTestId("is-net-income");
    await expect(net).toContainText("$5,187.50");
    await expect(net).toContainText("$17,079.53"); // the prior year's $17,079.5250
    await expect(net).toContainText("-69.6%"); // (5,187.50 − 17,079.52) / 17,079.52
    await expect(page.getByTestId("is-summary")).toHaveCount(0);
    // So each section total is on the page exactly once, in its own footer.
    await expect(page.getByTestId("income-statement").getByText("$28,822.50", {exact: true})).toHaveCount(1);
});

test("reports: P&L interval mode is a column per month and a Total, with no comparison", async ({page}) => {
    // In $, from the link: one commodity, so each Total is one figure.
    await page.goto("/reports?tab=is&in=%24");

    // Total is the default and lists first; Monthly turns the statement into
    // one column per month of the calendar-year range, plus their Total.
    const interval = page.getByLabel("Interval");
    await expect(interval).toHaveValue("total");
    await interval.selectOption("monthly");
    await expect(page).toHaveURL(/tab=is&from=2026-01-01&to=2026-12-31&interval=monthly/);

    const revenue = page.getByTestId("is-section-revenue");
    const heads = revenue.locator("thead th");
    await expect(heads.nth(1)).toHaveText("Jan 2026");
    await expect(heads.nth(12)).toHaveText("Dec 2026");
    await expect(heads.nth(13)).toHaveText("Total");
    // No comparison at all: no Prior column and no % change.
    await expect(page.getByRole("columnheader", {name: "Prior"})).toHaveCount(0);
    await expect(page.getByRole("columnheader", {name: "% change"})).toHaveCount(0);
    await expect(page.getByTestId("income-statement")).not.toContainText("$66,428.75");

    // The Total sums the months. Each posting is valued on its own date, so
    // it is the Total statement's own figure.
    await expect(revenue.locator("tfoot [data-column='total']")).toHaveText("$34,010.00");
    await expect(page.getByTestId("is-section-opex").locator("tfoot [data-column='total']")).toHaveText("$28,822.50");
    await expect(page.getByTestId("is-net-income").locator("[data-column='total']")).toHaveText("$5,187.50");

    // Back to Total: the comparative statement again.
    await interval.selectOption("total");
    await expect(revenue.locator("tfoot")).toContainText("-48.8%");
});

test("reports: cash flow takes From/To, adds a Total column, and Interval = Total is one column", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Reports"}).click();
    await page.getByRole("tab", {name: "Cash Flow"}).click();

    // From/To replaced End + Periods; the default is the trailing twelve months.
    await expect(page.getByLabel("From", {exact: true})).toHaveValue("2025-08-01");
    await expect(page.getByLabel("To", {exact: true})).toHaveValue("2026-07-08");
    await expect(page.getByLabel("Number of periods")).toHaveCount(0);
    await expect(page.getByLabel("End", {exact: true})).toHaveCount(0);
    await expect(page).toHaveURL(/tab=cf&from=2025-08-01&to=2026-07-08&interval=monthly/);

    // Twelve months, then a Total summing everything to its left. The
    // statement reconciles to cash in $, the books' main money: $48,435.99 at
    // the end less $31,292.49 at the start, each at that day's rates —
    // `hledger bal type:C -e 2026-07-09 --value=2026-07-08,$` and
    // `hledger bal type:C -e 2025-08-01 --value=2025-07-31,$`.
    const headers = page.getByTestId("cf-section-operating").locator("thead th:not(:first-child)");
    await expect(headers.first()).toHaveText("Aug 2025");
    await expect(headers.nth(11)).toHaveText("Jul 2026");
    await expect(headers.nth(12)).toHaveText("Total");
    const net = page.getByTestId("cf-net-change");
    await expect(net.locator("td").last()).toContainText("$17,143.50");

    // Interval = Total: ONE column, and the chart asks for a wider range
    // instead of drawing a single point.
    await page.getByLabel("Interval").selectOption("total");
    await expect(headers).toHaveText(["Amount"]);
    await expect(net.locator("td")).toHaveCount(1);
    await expect(net.locator("td")).toContainText("$17,143.50");
    await expect(page.getByTestId("cashflow-chart-empty")).toContainText("Only one period");

    // Net Worth keeps End + Periods and never offers Total.
    await page.getByRole("tab", {name: "Net Worth"}).click();
    await expect(page.getByLabel("Number of periods")).toHaveCount(1);
    await expect(page.getByLabel("Interval").locator("option")).toHaveText(["Monthly", "Quarterly", "Yearly"]);
});

test("reports: an end date set on one tab carries to the others, for the session only", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Reports"}).click();
    await page.getByRole("tab", {name: "Balance Sheet"}).click();
    await page.getByLabel("As of").fill("2026-03-31");
    await expect(page).toHaveURL(/tab=bs&asof=2026-03-31/);

    // The P&L's default start is relative to its end, so it becomes year to date.
    await page.getByRole("tab", {name: "P&L"}).click();
    await expect(page.getByLabel("From", {exact: true})).toHaveValue("2026-01-01");
    await expect(page.getByLabel("To", {exact: true})).toHaveValue("2026-03-31");

    // Cash flow keeps its trailing twelve months, ending there.
    await page.getByRole("tab", {name: "Cash Flow"}).click();
    await expect(page.getByLabel("From", {exact: true})).toHaveValue("2025-04-01");
    await expect(page.getByLabel("To", {exact: true})).toHaveValue("2026-03-31");

    // Leaving Reports and coming back in the same session keeps it.
    await page.getByRole("link", {name: "Journal"}).click();
    await page.getByRole("link", {name: "Reports"}).click();
    await page.getByRole("tab", {name: "Net Worth"}).click();
    await expect(page.getByLabel("End", {exact: true})).toHaveValue("2026-03-31");

    // Nothing is persisted: a fresh load starts from today's defaults.
    await page.goto("/reports?tab=bs");
    await expect(page.getByLabel("As of")).toHaveValue("2026-07-08");
    await page.getByRole("tab", {name: "P&L"}).click();
    await expect(page.getByLabel("From", {exact: true})).toHaveValue("2026-01-01");
    await expect(page.getByLabel("To", {exact: true})).toHaveValue("2026-12-31");
});

test("reports: an old cash-flow link with end and count still opens the same columns", async ({page}) => {
    await page.goto("/reports?tab=cf&end=2026-07-08&interval=monthly&count=3&depth=2");
    await expect(page.getByLabel("From", {exact: true})).toHaveValue("2026-05-01");
    await expect(page.getByLabel("To", {exact: true})).toHaveValue("2026-07-08");
    await expect(page.getByTestId("cf-section-operating").locator("thead th:not(:first-child)")).toHaveText(["May 2026", "Jun 2026", "Jul 2026", "Total"]);
    await expect(page).toHaveURL(/tab=cf&from=2026-05-01&to=2026-07-08&interval=monthly&depth=2/);
});

test("reports: P&L flow panels print their total only while shut", async ({page}) => {
    // In $, from the link: the diagrams follow the P&L's Commodities choice.
    await page.goto("/reports?tab=is&in=%24");

    // Both panels default to open (settings.flowsInOpen / flowsOutOpen), and the
    // beforeEach rewrites the whole settings key on every page load, so the
    // collapse below cannot reach the next test.
    const moneyIn = page.getByTestId("sankey-panel-money-in");
    const moneyOut = page.getByTestId("sankey-panel-money-out");
    await expect(moneyIn.getByTestId("sankey-legend-money-in")).toHaveCount(1);
    await expect(moneyOut.getByTestId("sankey-legend-money-out")).toHaveCount(1);

    // "Money out" decomposes the Expenses box, so its graph total IS the figure
    // that box's footer prints. Open, the panel must not repeat it: the node
    // labels carry the detail and the footer below carries the total. This is the
    // other half of the one-and-only-one count above.
    const outTotal = moneyOut.getByText("$28,822.50", {exact: true});
    await expect(outTotal).toHaveCount(0);

    // Shut, the header figure is the only number the panel has left, and it is
    // the reason the arrow is worth clicking. "Money in" stays open, which is
    // what keeps the flows fetched at all: stores/flows asks for nothing while
    // both flags are false, and a shut panel with no report shows no figure.
    await moneyOut.getByRole("checkbox", {name: "Toggle Money out"}).uncheck();
    await expect(outTotal).toHaveCount(1);
    await expect(moneyOut.locator(".collapse-title")).toContainText("$28,822.50");
    await expect(page.getByTestId("income-statement").getByText("$28,822.50", {exact: true})).toHaveCount(2);
    // The open panel's header carries a title and an arrow and no figure of any kind.
    await expect(moneyIn.locator(".collapse-title")).not.toContainText("$");
});

test("reports: net worth and cash flow draw their charts above the tables", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Reports"}).click();

    // Net worth: one stacked column per year, assets up and liabilities down
    // (the mortgage by its declared type), and exactly the table's accounts
    // under the table's own labels — at the default depth, assets › bank ›
    // checking, savings, wise, then the collapsed chains, then liabilities.
    await page.getByRole("tab", {name: "Net Worth"}).click();
    const worth = page.getByTestId("networth-chart-panel");
    await expect(worth.getByTestId("networth-chart")).toBeVisible();
    await expect(worth.getByTestId("networth-chart-legend").locator("li")).toHaveText([
        "checking",
        "savings",
        "wise",
        "broker:taxable",
        "property:home",
        "vehicles:car",
        "cc:visa",
        "mortgage",
        "Net worth",
    ]);
    await expect(page.locator('tr[data-account="liabilities:mortgage"] th')).toHaveText("mortgage");
    // Five yearly buckets is few enough to label every net point — every one
    // that holds anything: sample.journal starts in 2024, so 2022 and 2023 are
    // empty columns and get no "$0" label.
    await expect(worth.locator("g.lc-net-point")).toHaveCount(3);

    // Cash flow: one stacked series per activity, plus the effect of
    // exchange rates (the May dollars-to-euros change), and no breakdown
    // toggle. In $, the books' main money, every amount can be drawn.
    await page.getByRole("tab", {name: "Cash Flow"}).click();
    const cash = page.getByTestId("cashflow-chart-panel");
    await expect(cash.getByTestId("cashflow-chart-legend").locator("li")).toContainText(["Operating", "Investing", "Exchange rates", "Net change in cash"]);
    await expect(cash.getByTestId("cashflow-chart-omitted")).toHaveCount(0);
    await expect(cash.getByRole("radiogroup")).toHaveCount(0);
    // The cash detail under the statement is open by default.
    await expect(page.locator('[data-testid="cf-cash-ending"] tr[data-account="assets:bank:checking"]')).toBeVisible();

    // As recorded, euros cannot be drawn on the $ axis, and neither can the 5
    // GLD that sample.journal moves in from equity with no cost (one of its
    // deliberate problems); the note names both.
    await page.goto("/reports?tab=cf&show=recorded");
    await expect(cash.getByTestId("cashflow-chart-omitted")).toContainText("EUR, GLD not shown");
});

test("reports: the net worth tooltip names the segment under the pointer, else the column top to bottom", async ({page}) => {
    await page.goto("/reports?tab=nw&end=2026-07-08&interval=yearly&count=5&depth=3");
    const chart = page.getByTestId("networth-chart");
    await expect(chart.locator(".lc-bars-bar").first()).toBeAttached();

    // The last column's segments, top of the chart first.
    const column = await chart.locator(".lc-bars-bar").evaluateAll((paths) => {
        const boxes = paths.map((p) => ({box: p.getBoundingClientRect(), fill: p.getAttribute("fill")}));
        const right = Math.max(...boxes.map((b) => b.box.x));
        return boxes
            .filter((b) => Math.abs(b.box.x - right) < 1)
            .sort((a, b) => a.box.y - b.box.y)
            .map(({box, fill}) => ({x: box.x, y: box.y, width: box.width, height: box.height, fill}));
    });
    expect(column.length).toBeGreaterThan(1);
    const tallest = column.reduce((a, b) => (b.height > a.height ? b : a));

    const tooltip = page.getByTestId("networth-chart-tooltip");
    const items = tooltip.locator(":scope > div.items-center:not(.border-t)");
    const swatches = (): Promise<string[]> => items.evaluateAll((rows) => rows.map((row) => row.querySelector("span")?.style.borderColor ?? ""));

    // Directly over a segment: that segment alone, then the net.
    await page.mouse.move(tallest.x + tallest.width / 2, tallest.y + tallest.height / 2);
    await expect(items).toHaveCount(1);
    await expect(tooltip).toContainText("Net worth");

    // Beside the bar, in the same bucket: every segment, in the column's order.
    await page.mouse.move(tallest.x + tallest.width + 8, tallest.y + tallest.height / 2);
    await expect(items).toHaveCount(column.length);
    const colour = (hex: string | null): string => (hex === null ? "" : `rgb(${[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(", ")})`);
    expect(await swatches()).toEqual(column.map((segment) => colour(segment.fill)));
});

test("reports: P&L groups start collapsed and open to their accounts", async ({page}) => {
    // The range the ground-truth table pins, rather than the default
    // calendar year, so the figures below are the ones hledger printed for it.
    // No `depth`: absent is the P&L's unlimited default. As recorded, from the
    // link: restaurants hold dollars and 18,75 EUR, side by side.
    await page.goto("/reports?tab=is&from=2026-01-01&to=2026-07-08&show=recorded");

    const expenses = page.getByTestId("is-section-opex");
    const food = expenses.getByRole("button", {name: "Food"});

    // Collapsed by default: the group SUBTOTAL is the whole reading, and the
    // accounts behind it are not on the page at all.
    await expect(food).toHaveAttribute("aria-expanded", "false");
    await expect(expenses).toContainText("$1,632.63");
    await expect(page.locator('[data-account="expenses:food"]')).toHaveCount(0);
    await expect(page.locator('[data-account="expenses:food:groceries"]')).toHaveCount(0);

    // Expanded: the drill-down appears, and its parts still add to the subtotal
    // the collapsed row showed ($1,272.50 + $360.13 = $1,632.63).
    await food.click();
    await expect(food).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator('[data-account="expenses:food:groceries"]')).toContainText("$1,272.50");
    await expect(page.locator('[data-account="expenses:food:restaurants"]')).toContainText("$360.13");
    await expect(page.locator('[data-account="expenses:food:restaurants"]')).toContainText("EUR");

    // Full depth, as the engine's readable outline: rows are labelled
    // by their own segment with the full path on hover, and Housing's lone
    // account prints as one `Rent` row with no heading over it.
    await expect(page.locator('[data-account="expenses:food:groceries"] th span')).toHaveText("Groceries");
    await expect(page.locator('[data-account="expenses:food:groceries"] th span')).toHaveAttribute("title", "expenses:food:groceries");
    const housing = expenses.getByRole("button", {name: "Housing"});
    await housing.click();
    await expect(page.locator('[data-account="expenses:housing:rent"]')).toContainText("$13,125.00");
    await expect(page.locator('[data-account="expenses:housing:rent"] th span')).toHaveText("Rent");
    await expect(page.locator('[data-account="expenses:housing"]')).toHaveCount(0);

    // A group that ran in only ONE window still appears, with an explicit zero on
    // the other side — the union join the engine does over section/group/account
    // keys. Nothing landed in `expenses:unknown` during 2025-06-26..2025-12-31.
    // As recorded, in several commodities, there is no one commodity to write
    // the zero in, so it reads `0`, as `hledger is` prints it.
    const unknownRow = page.locator('[data-is-row="opex/Unknown"]');
    await expect(unknownRow).toContainText("$75.00");
    await expect(unknownRow.locator("td").nth(1)).toHaveText("0");
});

test("reports: P&L depth folds a group's accounts into their ancestor row", async ({page}) => {
    // `depth=2` is `hledger is --depth 2`: Food's two accounts fold into one
    // `expenses:food` row carrying the whole subtree, and the totals stay put.
    // As recorded: the dollar parts, beside 18,75 and 228,75 EUR.
    await page.goto("/reports?tab=is&from=2026-01-01&to=2026-07-08&depth=2&show=recorded");

    const expenses = page.getByTestId("is-section-opex");
    await expenses.getByRole("button", {name: "Food"}).click();
    await expect(page.locator('[data-account="expenses:food"]')).toContainText("$1,632.63");
    await expect(page.locator('[data-account="expenses:food:groceries"]')).toHaveCount(0);
    await expect(expenses.locator("tfoot")).toContainText("$28,559.44");
    await expect(page.locator('input[aria-label="Account depth"]')).toHaveValue("2");
});

test("reports: balance-sheet groups start collapsed and open to their accounts", async ({page}) => {
    // No `depth`: the tab has no such control any more and asks the engine for an
    // unclamped report, so the URL carries nothing about it. (A bookmarked
    // `&depth=3` still loads — `searchToParams` is not tab-gated — it is just
    // ignored here and dropped from the address bar on the next mirror.)
    // In $, so the EUR, stock and home balances read in dollars.
    await page.goto("/reports?tab=bs&asof=2026-07-08&in=%24");

    const assets = page.getByTestId("bs-section-assets");
    const cash = assets.getByRole("button", {name: "Cash and cash equivalents"});

    // Collapsed by default: the group SUBTOTAL is the whole reading, and the
    // accounts behind it are not on the page at all.
    await expect(cash).toHaveAttribute("aria-expanded", "false");
    await expect(assets).toContainText("$48,435.99");
    await expect(assets).not.toContainText("$41,826.24"); // the assets:bank drill-down
    await expect(page.locator('[data-account="assets:bank"]')).toHaveCount(0);
    await expect(page.locator('[data-account="assets:bank:checking"]')).toHaveCount(0);

    // Expanded: the outline appears, and its parts still add to the
    // subtotal the collapsed row showed ($27,668.81 + $13,500.00 + $657.43,
    // plus assets:broker:taxable:cash $6,609.75 = the group's $48,435.99). The
    // three bank accounts sit under a `Bank` heading that carries no figure of
    // its own, so their $41,826.24 is printed nowhere.
    await cash.click();
    await expect(cash).toHaveAttribute("aria-expanded", "true");
    const bank = page.locator('[data-account="assets:bank"]');
    await expect(bank).toHaveText("Bank");
    await expect(bank.locator("th span")).toHaveAttribute("title", "assets:bank");
    await expect(assets).not.toContainText("$41,826.24");
    await expect(page.locator('[data-account="assets:bank:checking"]')).toContainText("Checking");
    await expect(page.locator('[data-account="assets:bank:checking"]')).toContainText("$27,668.81");
    await expect(page.locator('[data-account="assets:broker:taxable:cash"]')).toContainText("$6,609.75");

    // Full depth, so the Wise EUR account is reachable. It is FOUR segments
    // down, and `assets:bank:wise` has no sibling in the group, so the lone
    // chain is one row under its leaf's label, the full path on hover.
    await expect(page.locator('[data-account="assets:bank:wise:eur"]')).toContainText("$657.43");
    await expect(page.locator('[data-account="assets:bank:wise:eur"] th span')).toHaveAttribute("title", "assets:bank:wise:eur");
    await expect(page.locator('[data-account="assets:bank:wise"]')).toHaveCount(0);
});

test("reports: the balance sheet switches between a single date and one column per period", async ({page}) => {
    // In $, from the link, so every column's total is one figure.
    await page.goto("/reports?tab=bs&in=%24");

    // A single date by default, under its old URL, with no From.
    const interval = page.getByLabel("Interval");
    await expect(interval).toHaveValue("total");
    await expect(interval.locator("option:checked")).toHaveText("Single date");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08&in=%24$/);
    await expect(page.getByLabel("From")).toHaveCount(0);
    const assetsHead = page.getByTestId("bs-section-assets").locator("thead tr").last().locator("th");
    await expect(assetsHead.nth(1)).toHaveText("Amount");

    // Quarterly: From appears (the trailing year to As of), and each column is
    // the sheet at a quarter's end, the last at As of. These are the figures
    // `/api/reports/balancesheet/grouped?asOf=<that date>` serves.
    await interval.selectOption("quarterly");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08&from=2025-08-01&interval=quarterly&in=%24/);
    await expect(page.getByLabel("From")).toHaveValue("2025-08-01");
    await expect(assetsHead.nth(1)).toHaveText("Q3 2025");
    await expect(assetsHead.last()).toHaveText("Q3 2026");
    await expect(assetsHead.last()).toHaveAttribute("title", "as of 2026-07-08");
    const total = page.getByTestId("bs-section-assets").locator("tfoot td");
    await expect(total).toHaveCount(5);
    await expect(total.last()).toContainText("$547,858.62");
    await expect(page.getByTestId("bs-tie-out")).toContainText("Balanced");

    // Groups still open, across every column.
    const cash = page.getByTestId("bs-section-assets").getByRole("button", {name: "Cash and cash equivalents"});
    await cash.click();
    await expect(page.locator('[data-account="assets:bank:checking"] td')).toHaveCount(5);
    await expect(page.locator('[data-account="assets:bank:checking"] td').last()).toContainText("$27,668.81");

    // A shared link reproduces the mode, and Single date goes back to the old sheet and URL.
    await page.reload();
    await expect(interval).toHaveValue("quarterly");
    await expect(total).toHaveCount(5);
    await interval.selectOption("total");
    await expect(page).toHaveURL(/tab=bs&asof=2026-07-08&in=%24$/);
    await expect(total).toHaveCount(1);
    await expect(total).toContainText("$547,858.62");
});

// UNRUN in the sandbox this was written in — no browser could be launched — so
// every figure below comes from `fixtures/native/v1/balancesheet-grouped.json`,
// the bytes the engine actually produced for this journal, rather than from our
// own rendering.
//
// The ADAPTIVE half of this feature has no e2e: `fixtures/sample.journal` now
// carries `bsterm: noncurrent` on the home, the car and the mortgage, so the
// only journal this stack serves is a classified one. "A journal that tags
// nothing renders exactly what it rendered before" is pinned instead by
// `balanceSheetRows.test.ts` and `BalanceSheetView.svelte.test.ts`, which can
// hold both shapes side by side.
test("reports: balance sheet bands assets and liabilities into current and non-current", async ({page}) => {
    // In $, so the bands' subtotals are the dollar figures below.
    await page.goto("/reports?tab=bs&asof=2026-07-08&in=%24");

    const assets = page.getByTestId("bs-section-assets");
    const current = page.getByTestId("bs-subsection-assets-current");

    // Both bands, current FIRST — the engine's ordering, which the row model
    // relies on to know where one band ends and the next begins.
    await expect(assets.locator('[data-testid^="bs-subsection-"]')).toHaveText(["Current", "Non-current"]);

    // Each band closes on its own subtotal, labelled by the ENGINE — note
    // "assets" against "liabilities" below, which is why the label is a wire
    // field and not something composed on this side.
    //   Current     = cash $48,435.99
    //   Non-current = total assets $547,858.62 − current $48,435.99
    //               = $499,422.63, the investments now including GLD and
    //               TSLA at the prices their costs imply
    await expect(page.getByTestId("bs-subtotal-assets-current")).toContainText("Total current assets");
    await expect(page.getByTestId("bs-subtotal-assets-current")).toContainText("$48,435.99");
    await expect(page.getByTestId("bs-subtotal-assets-noncurrent")).toContainText("Total non-current assets");
    await expect(page.getByTestId("bs-subtotal-assets-noncurrent")).toContainText("$499,422.63");

    // The bands are parts; the box footer is still the whole, and still the
    // figure the tie-out ties to.
    await expect(assets.locator("tfoot")).toContainText("$547,858.62");

    // A subheading is a heading, not a line: the band's total is on the row that
    // closes it, and printing it twice would invite a hunt for the difference.
    await expect(current).toHaveText("Current");

    // Liabilities band on the same axis with their own prose: the $1,546.92 visa
    // balance is current, the $336,000.00 mortgage is not.
    await expect(page.getByTestId("bs-subtotal-liabilities-current")).toContainText("Total current liabilities");
    await expect(page.getByTestId("bs-subtotal-liabilities-current")).toContainText("$1,546.92");
    await expect(page.getByTestId("bs-subtotal-liabilities-noncurrent")).toContainText("$336,000.00");

    // Equity is never banded, in any journal.
    await expect(page.getByTestId("bs-subsection-equity-current")).toHaveCount(0);
    await expect(page.getByTestId("bs-subsection-equity-noncurrent")).toHaveCount(0);
    await expect(page.getByTestId("bs-subtotal-equity-noncurrent")).toHaveCount(0);
});

test("reports: the balance-sheet cursor walks past the band rows", async ({page}) => {
    // Bands are not cursorable: neither a subheading nor a subtotal can be
    // expanded or drilled into, so stopping on one would be a stop where Enter
    // does nothing. `j` from a fresh load must therefore land on the first GROUP
    // — Cash and cash equivalents — and not on the "Current" heading above it.
    await page.goto("/reports?tab=bs&asof=2026-07-08");
    await expect(page.getByTestId("bs-subsection-assets-current")).toBeVisible();

    await page.keyboard.press("j");
    await expect(page.locator("[aria-current='true']")).toContainText("Cash and cash equivalents");

    // The next stop is the first group of the NEXT band, walking over that
    // band's subtotal and its heading both.
    await page.keyboard.press("j");
    await expect(page.locator("[aria-current='true']")).toContainText("Investments");

    // And the disclosures still work inside a band.
    await page.getByTestId("bs-section-assets").getByRole("button", {name: "Property"}).click();
    await expect(page.locator('[data-account="assets:property:home"]')).toBeVisible();
});

test("problems badge shows the deliberate problem count", async ({page}) => {
    await page.goto("/");

    // The three deliberate problems + the three stock warnings
    // (no future-dated txns at the pinned clock).
    await expect(page.getByRole("button", {name: "6 problems"})).toBeVisible();
});
