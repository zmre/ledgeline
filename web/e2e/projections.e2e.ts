// E2E for the Projections tab against the REAL stack: the ledgeline engine
// serving fixtures/sample.journal on :5099 (playwright.config.ts webServer) with
// the built SPA in front. Same pinned clock + localStorage seeding as the other
// suites.
//
// # READ-ONLY, deliberately
//
// Nothing here writes a file, for the reason `budget.e2e.ts` gives at length:
// the e2e engine is launched over a COMMITTED fixture that five other specs
// assert exact numbers from, there is no scratch journal to redirect a save
// into, and a spec that wrote one would leave the working tree dirty and stop
// being idempotent the second time it ran.
//
// Save As does not change the rule: the write path is proved
// in `crates/ledgeline-core/tests/projection_files.rs` and
// `crates/ledgeline-server/tests/projection_endpoints.rs`, AGAINST THE BYTES,
// which is a far stronger check than clicking a button. What is asserted here
// is the half those cannot reach: that the file controls are on the page, that
// the picker lists what the engine found, and that the Save As dialog shows the
// path it would write BEFORE it writes it. The dialog is opened and cancelled;
// its Save button is never pressed.
//
// # Fixture facts
//
// `fixtures/sample.journal`'s `~` rules (a monthly household budget and a
// yearly travel fund) seed `source: "journal"` rows for the accounts they
// budget. Everything else, income:salary included, is unbudgeted and seeds a
// `source: "unbudgeted"` row described as an average of its trailing window.
// Those unbudgeted accounts are the same gaps `budget.e2e.ts` opens its
// "Not budgeted" section on. The seed's rows are in
// `fixtures/native/v1/projections-seed.json`.
//
// Note the one thing this spec cannot pin: the engine takes opening balances as
// of ITS today, and `page.clock` only moves the browser's. So nothing here
// asserts a projected figure — only that the tab is reachable, seeds, and
// renders all six readings, the statements with their divider.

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

test("projections: is a top-level tab, reachable from the nav", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Projections"}).click();
    await expect(page).toHaveTitle("Ledgeline — Projections");
    await expect(page.getByRole("heading", {name: "Projections", exact: true})).toBeVisible();
});

test("projections: seeds the scenario list from the journal, flagging what it estimated", async ({page}) => {
    await page.goto("/projections");

    // One card per seeded rule, in the seed's order; each posting badged by its account's type.
    const list = page.getByTestId("projection-list");
    await expect(list.getByTestId("projection-entry").first()).toBeVisible();
    const salary = list.locator('[data-testid="projection-entry"][data-key="gap:income:salary:$"]');
    await expect(salary.getByTestId("entry-postings").locator('[data-type-badge="income"]')).toBeVisible();

    // No `~` rule in sample.journal budgets income:salary, so its seeded rule
    // is an average of the trailing twelve months — and says so, rather than
    // reading as something the user wrote.
    await expect(salary.locator('[data-badge="estimated"]')).toBeVisible();
    await expect(salary).toContainText("average over");
    await expect(page.getByTestId("projection-seeded")).toContainText("nothing is saved until you Save as");

    // The card and the dialog both show the sign the file holds, and a typed
    // minus is written as is.
    await expect(salary.getByTestId("entry-postings")).toContainText("−$");
    await salary.getByTestId("entry-edit").click();
    const dialog = page.getByTestId("entry-dialog");
    const amount = dialog.getByLabel("Amount for income:salary");
    await expect(amount).toHaveValue(/^-\d/);
    await amount.fill("-12000");
    await amount.blur();
    await expect(dialog.getByTestId("entry-dialog-writes")).toContainText("income:salary  $-12000");
    await dialog.getByTestId("entry-dialog-cancel").click();
    await expect(dialog).toHaveCount(0);
});

test("projections: an asset rule is added from the Add menu, and its balance is the ledger's own, greyed", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();

    await page.getByTestId("projection-add-menu").click();
    await page.getByTestId("row-menu").getByRole("menuitem", {name: "Asset"}).click();
    const dialog = page.getByTestId("entry-dialog");
    await expect(dialog.getByRole("heading", {name: "New asset rule"})).toBeVisible();
    // Opened on the journal's own asset tree; nothing is added until Done.
    const account = dialog.getByLabel(/^Account for /);
    await expect(account).toHaveValue("assets:");
    await account.fill("assets:broker:taxable");
    await account.press("Enter");
    await dialog.getByLabel("Description").fill("brokerage");
    await dialog.getByLabel("Description").blur();
    await expect(dialog.getByTestId("entry-dialog-writes")).toContainText("assets:broker:taxable");
    await dialog.getByTestId("entry-dialog-done").click();
    await expect(dialog).toHaveCount(0);

    const card = page.getByTestId("projection-entry").filter({hasText: "brokerage"});
    await expect(card.locator('[data-type-badge="asset"]').first()).toBeVisible();
    await expect(page.getByTestId("projection-dirty")).toBeVisible();

    // Once the run lands, the balance box is EMPTY with the journal's figure
    // as its placeholder — "greyed until you type over it".
    // A projection run under the whole suite's load can take a while.
    await expect(card.getByTestId("entry-balance")).toContainText("(journal)", {timeout: 20_000});
    await card.getByTestId("entry-edit").click();
    const balance = dialog.getByLabel("Balance for assets:broker:taxable");
    await expect(balance).toHaveValue("");
    await expect(balance).toHaveAttribute("placeholder", /^\d/);
    await balance.fill("640000");
    await balance.blur();
    await expect(dialog.getByRole("button", {name: "Use the journal's balance for assets:broker:taxable"})).toBeVisible();
    await dialog.getByTestId("entry-dialog-cancel").click();
});

test("projections: an automatic posting rule is added and edited as a form", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();

    await page.getByTestId("projection-add-menu").click();
    await page.getByTestId("row-menu").getByRole("menuitem", {name: "Automatic posting"}).click();
    const dialog = page.getByTestId("entry-dialog");
    await expect(dialog.getByText("forecasts only")).toBeVisible();
    await dialog.getByLabel("Matched account for this rule").fill("income:salary");
    await dialog.getByLabel("Matched account for this rule").press("Enter");
    await dialog.getByLabel("Account for posting 1 of this rule").fill("expenses:taxes");
    await dialog.getByLabel("Account for posting 1 of this rule").press("Enter");
    await dialog.getByLabel("Percent for posting 1 of this rule").fill("10");
    await dialog.getByLabel("Percent for posting 1 of this rule").blur();

    // The preview reads the seeded salary rule; the exact text comes from the engine.
    await expect(dialog.getByTestId("auto-rule-preview")).toContainText("to expenses:taxes on each");
    await expect(dialog.getByTestId("entry-dialog-writes")).toContainText("tag:_generated-transaction");
    await dialog.getByTestId("entry-dialog-done").click();

    const rule = page.locator('[data-testid="projection-entry"][data-kind="auto"]');
    await expect(rule).toHaveCount(1);
    await expect(rule).toContainText("is projected");
    await expect(page.getByTestId("projection-runway")).toBeVisible();

    await rule.getByTestId("row-menu-trigger").click();
    await page.getByTestId("row-menu").getByRole("menuitem", {name: "Delete"}).click();
    await expect(rule).toHaveCount(0);
});

test("projections: opens on the runway over two years with two periods of actuals, and says so in the URL", async ({page}) => {
    await page.goto("/projections");

    await expect(page.getByRole("tab", {name: "Runway"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByLabel("Number of periods")).toHaveValue("24");
    await expect(page.getByLabel("Actual periods before the projection")).toHaveValue("2");
    await expect(page.getByLabel("Interval")).toHaveValue("monthly");
    await expect(page).toHaveURL(/tab=cash&interval=monthly&count=24&lookback=2/);
});

test("projections: the runway and statements render, the runway in words and the statements with their divider", async ({page}) => {
    await page.goto("/projections");

    await expect(page.getByTestId("projection-cash")).toBeVisible();
    // The question the tab exists for, answered above the picture of it.
    // sample.journal's seed builds cash: TOTAL cash never closes below zero,
    // so there is no runway (this used to be a false
    // "Cash turns negative in Jul 2026" off unvalued EUR seed lines).
    await expect(page.getByTestId("projection-runway")).toContainText("Cash never turns negative");
    await expect(page.getByTestId("projection-cash-chart")).toBeVisible();
    // The Actuals control's months come first, then the forecast, with the
    // statements' divider between the last actual tick and the first forecast one.
    const chart = page.getByTestId("projection-cash-chart");
    const divider = chart.locator('[data-rule="projected"]');
    await expect(divider).toHaveCount(1);
    // One point per period (the chart draws them up to 31 periods): their
    // centres, left to right, are where each period's closing balance sits.
    // Waited for: the divider can be up before the points are (under a loaded
    // full run this read 0 circles).
    await expect.poll(() => chart.locator("svg circle").count()).toBeGreaterThan(3);
    const points = await chart
        .locator("svg circle")
        .evaluateAll((circles) =>
            [...new Set(circles.map((circle) => Math.round(circle.getBoundingClientRect().x + circle.getBoundingClientRect().width / 2)))].sort((a, b) => a - b)
        );
    const rule = await divider.evaluate((line) => line.getBoundingClientRect().x);
    // Two actual months by default: the rule sits between the 2nd and 3rd points.
    expect(points.length).toBeGreaterThan(3);
    expect(rule).toBeGreaterThan(points[1]!);
    expect(rule).toBeLessThan(points[2]!);

    // The Reports tab's own statements, over actuals and then the forecast.
    await page.getByRole("tab", {name: "Balance sheet"}).click();
    const sheet = page.getByTestId("projection-bs");
    await expect(sheet.getByTestId("balance-sheet")).toBeVisible();
    await expect(sheet.getByTestId("bs-section-assets").getByTestId("projected-label")).toHaveText("Projected");
    await expect(sheet.getByTestId("bs-tie-out")).toContainText("Balanced");

    await page.getByRole("tab", {name: "Income statement"}).click();
    await expect(page.getByTestId("projection-is").getByTestId("income-statement")).toBeVisible();
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toHaveText("Projected");

    await page.getByRole("tab", {name: "Cash flow"}).click();
    await expect(page.getByTestId("projection-cf").getByTestId("cash-flow-statement")).toBeVisible();
    await expect(page.getByTestId("projection-cf").getByTestId("projected-label").first()).toHaveText("Projected");
});

test("projections: picking a reading brings the interval/depth controls to the top of the window, just under the pinned header", async ({page}) => {
    await page.setViewportSize({width: 1280, height: 800});
    await page.goto("/projections?tab=bs");
    await expect(page.getByTestId("projection-bs").getByTestId("balance-sheet")).toBeVisible();
    const controls = page.getByTestId("projection-controls");
    const header = page.getByTestId("app-header");
    // From the bottom of a long balance sheet to Journal, whose panel is a
    // one-line placeholder until its run lands: the page must not shrink out
    // from under the controls and leave them at the bottom of the viewport.
    await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
    for (const name of ["Journal", "Income statement", "Runway"]) {
        await page.getByRole("tab", {name}).click();
        await expect(page.getByRole("tab", {name})).toHaveAttribute("aria-selected", "true");
        await expect
            .poll(
                async () => {
                    const [c, h] = [await controls.boundingBox(), await header.boundingBox()];
                    return c === null || h === null ? Infinity : Math.abs(Math.round(c.y - (h.y + h.height)));
                },
                {message: `${name}: controls just under the header`}
            )
            .toBeLessThanOrEqual(1);
    }
});

test("the header stays pinned at the top of the window while the page scrolls", async ({page}) => {
    await page.setViewportSize({width: 1280, height: 600});
    await page.goto("/projections?tab=bs");
    await expect(page.getByTestId("projection-bs").getByTestId("balance-sheet")).toBeVisible();
    await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(200);
    const header = page.getByTestId("app-header");
    await expect(header).toBeInViewport();
    expect(Math.round((await header.boundingBox())?.y ?? -1)).toBe(0);
    await expect(header.getByRole("link", {name: "Projections"})).toBeVisible();
});

test("projections: the Accounts tab reads assets as balances with a Δ and flows as changes, with empty accounts on request", async ({page}) => {
    await page.goto("/projections?tab=accounts");
    await expect(page.getByRole("tab", {name: "Accounts"})).toHaveAttribute("aria-selected", "true");
    const view = page.getByTestId("projection-accounts");
    const table = view.getByTestId("accounts-table");
    await expect(table).toBeVisible();
    await expect(table.getByTestId("projected-label")).toHaveText("Projected");
    await expect(page).toHaveURL(/empty=0/);
    // Each section says how it reads, and its last column follows.
    const assets = table.locator('[data-testid="account-section"][data-section="assets"]');
    await expect(assets).toHaveAttribute("data-reading", "balance");
    await expect(assets.locator('[data-column="summary-heading"]')).toHaveText("Δ over the period");
    await expect(assets.locator('[data-testid="account-section-total"] [data-column="summary"]')).toContainText("Δ");
    const expenses = table.locator('[data-testid="account-section"][data-section="expenses"]');
    await expect(expenses).toHaveAttribute("data-reading", "change");
    await expect(expenses.locator('[data-column="summary-heading"]')).toHaveText("Total");
    // The help text says it in words.
    await expect(view.getByTestId("account-report-help")).toContainText("balance at the end of each period");
    // No Change/Balance switch any more.
    await expect(view.getByRole("button", {name: "Balance"})).toHaveCount(0);
    // `expenses:shopping` is declared in sample.journal and never posted to.
    await expect(table.locator('[data-account="expenses:shopping"]')).toHaveCount(0);
    await view.getByRole("checkbox", {name: "Show empty accounts"}).check();
    await expect(page).toHaveURL(/empty=1/);
    await expect(table.locator('[data-account="expenses:shopping"]')).toHaveCount(1);
});

test("projections: the Journal tab lists the generated transactions only, each naming its rule", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
    // Digit 6 is the Journal tab (focus is on the page, not in a field).
    await page.locator("h1").click();
    await page.keyboard.press("6");
    await expect(page.getByRole("tab", {name: "Journal"})).toHaveAttribute("aria-selected", "true");
    await expect(page).toHaveURL(/tab=journal/);
    const journal = page.getByTestId("forecast-journal");
    await expect(journal).toBeVisible();
    const first = journal.getByTestId("forecast-entry").first();
    await expect(first).toHaveAttribute("data-origin", "rule");
    // The seed is monthly rules, marked as hledger marks them.
    await expect(first).toContainText("~ monthly");
    await expect(journal.getByTestId("forecast-journal-count")).toContainText("Generated transactions 1–");

    // The search box narrows by the engine's own search text: an account the
    // first entry posts to finds it, and nonsense finds nothing.
    const account = (await first.locator("td[title]").first().getAttribute("title")) ?? "";
    expect(account).not.toBe("");
    const search = journal.getByTestId("forecast-journal-search");
    await search.fill(account.toUpperCase());
    await expect(journal.getByTestId("forecast-journal-count")).toContainText("Matching 1–");
    // Every entry still listed posts to an account containing the query.
    const accounts = await journal
        .getByTestId("forecast-entry")
        .evaluateAll((entries) => entries.map((entry) => [...entry.querySelectorAll("td[title]")].map((cell) => cell.getAttribute("title") ?? "")));
    expect(accounts.length).toBeGreaterThan(0);
    for (const names of accounts) expect(names.some((name) => name.includes(account))).toBe(true);
    await search.fill("zzz-no-such-text");
    await expect(journal.getByTestId("forecast-entry")).toHaveCount(0);
    await expect(journal.getByTestId("forecast-journal-count")).toContainText("No generated transaction matches");
    await search.fill("");
    await expect(journal.getByTestId("forecast-journal-count")).toContainText("Generated transactions 1–");
    await page.locator("h1").click();
    await page.keyboard.press("5");
    await expect(page.getByRole("tab", {name: "Accounts"})).toHaveAttribute("aria-selected", "true");
});

test("projections: a seeded rule shows its inferred counter-account greyed", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
    // On the card, the engine's default, marked as one; in the dialog, an empty
    // box with it as the placeholder — "greyed until you type over it".
    const housing = page.locator('[data-testid="projection-entry"][data-key="gap:expenses:housing:$"]');
    await expect(housing.getByTestId("entry-counter")).toContainText(/assets:.*\(default\)/);
    await housing.getByTestId("entry-edit").click();
    const counter = page.getByTestId("entry-dialog").getByLabel("Counter-account");
    await expect(counter).toHaveValue("");
    await expect(counter).toHaveAttribute("placeholder", /^assets:/);
    await page.getByTestId("entry-dialog-cancel").click();
    // Inferred from the most common pairing in history, ANY account type:
    // depreciation books against its contra-asset, never cash.
    const depreciation = page.locator('[data-testid="projection-entry"][data-key="gap:expenses:depreciation:$"]');
    await expect(depreciation.getByTestId("entry-counter")).toContainText("assets:vehicles:car:depreciation");
    await expect(page.getByLabel("Default cash account")).toHaveAttribute("placeholder", /^assets:/);
});

test("projections: a bookmarked URL reopens the same tab and window", async ({page}) => {
    await page.goto("/projections?tab=is&interval=yearly&count=5&lookback=1&depth=1");

    await expect(page.getByRole("tab", {name: "Income statement"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByLabel("Interval")).toHaveValue("yearly");
    await expect(page.getByLabel("Number of periods")).toHaveValue("5");
    await expect(page.getByLabel("Actual periods before the projection")).toHaveValue("1");
});

test("projections: a link to a retired reading opens the runway instead", async ({page}) => {
    await page.goto("/projections?tab=worth&interval=monthly&count=6&depth=2");
    await expect(page.getByRole("tab", {name: "Runway"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
});

test("projections: editing an entry marks the scenario edited and recomputes, once, on Done", async ({page}) => {
    // The whole point of carrying the scenario in the request body: an UNSAVED
    // edit projects. Asserted as a request going out and the page saying the
    // scenario has been edited — never as a figure, which depends on the
    // engine's own today.
    const runs: string[] = [];
    page.on("request", (request) => {
        if (request.url().includes("/api/projections/run")) runs.push(request.url());
    });

    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
    const before = runs.length;

    const housing = page.locator('[data-testid="projection-entry"][data-key="gap:expenses:housing:$"]');
    await housing.getByTestId("entry-edit").click();
    const dialog = page.getByTestId("entry-dialog");
    await dialog.getByLabel("Amount for expenses:housing").fill("2500");
    await dialog.getByLabel("Amount for expenses:housing").blur();
    await expect(dialog.getByTestId("entry-dialog-writes")).toContainText("$2500");
    // The draft is the dialog's: nothing ran, nothing is edited yet.
    expect(runs.length).toBe(before);
    await expect(page.getByTestId("projection-dirty")).toHaveCount(0);

    await dialog.getByTestId("entry-dialog-done").click();
    await expect(housing.getByTestId("entry-postings")).toContainText("$2,500.00");
    await expect(page.getByTestId("projection-dirty")).toBeVisible();
    await expect.poll(() => runs.length).toBeGreaterThan(before);
    // Nothing was written — an edit is an edit, and the "edited" badge stays up
    // until a save clears it. This test never saves.
    await expect(page.getByTestId("projection-file-select")).toHaveValue("");
});

test("projections: the list is driven from the keyboard", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
    await page.locator("h1").click();
    const entries = page.getByTestId("projection-list").getByTestId("projection-entry");
    await page.keyboard.press("j");
    await expect(entries.first()).toHaveAttribute("aria-current", "true");
    await page.keyboard.press("j");
    await expect(entries.nth(1)).toHaveAttribute("aria-current", "true");
    // t turns it off, in place; t again turns it back on.
    await page.keyboard.press("t");
    await expect(entries.nth(1)).toHaveAttribute("data-disabled", "true");
    await page.keyboard.press("t");
    await expect(entries.nth(1)).toHaveAttribute("data-disabled", "false");
    // Enter opens the dialog; Escape cancels it and focus comes back to the card.
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("entry-dialog")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("entry-dialog")).toHaveCount(0);
    await expect(entries.nth(1).getByTestId("entry-edit")).toBeFocused();
});

test("projections: a reload with a scenario file open shows its table, not a spinner", async ({page}) => {
    // The remembered file is reopened on mount INSTEAD of
    // seeding, and the table used to be gated on the seed alone — so with a
    // file open every reload span over the table forever, with no request
    // pending and nothing wrong in the engine. A read, never a write. The file
    // is at the top of fixtures/: the list stops at 200 files, so one in a
    // folder can drop off it when fixtures are added.
    const id = "sample-projection.journal";
    await page.addInitScript(
        ([url, token, remembered]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, lastProjectionId: remembered}));
        },
        [API_URL, API_TOKEN, id]
    );

    await page.goto("/projections");
    for (const visit of ["first load", "reload"]) {
        if (visit === "reload") await page.reload();
        await expect(page.getByTestId("projection-file-select"), visit).toHaveValue(id);
        await expect(page.getByTestId("projection-entry").first(), visit).toBeVisible();
        await expect(page.getByLabel("Loading a starting scenario"), visit).toHaveCount(0);
        await expect(page.getByTestId("projection-cash"), visit).toBeVisible();
    }
});

test("projections: changing the window re-asks the engine and mirrors to the URL", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();

    await page.getByLabel("Interval").selectOption("quarterly");
    await expect(page).toHaveURL(/interval=quarterly/);
    await expect(page.getByTestId("projection-cash-chart")).toBeVisible();

    await page.getByLabel("Actual periods before the projection").fill("0");
    await page.getByLabel("Actual periods before the projection").blur();
    await expect(page).toHaveURL(/lookback=0/);
});

// ---------------------------------------------------------------------------
// Scenario files — READ-ONLY
//
// Nothing below writes. The picker is read, the dialog is opened and cancelled,
// and the one assertion that matters — the path shown before the write — is
// made against the dialog's own preview rather than against a file on disk.
// ---------------------------------------------------------------------------

test("projections: the file bar lists the journals beside the fixture", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-file-bar")).toBeVisible();

    const picker = page.getByTestId("projection-file-select");
    // A seeded scenario has no file of its own, and the picker says so rather
    // than showing a blank box.
    await expect(picker).toHaveValue("");
    await expect(picker.locator("option", {hasText: "Seeded from your journal"})).toHaveCount(1);
    // The fixture journal itself is a `*.journal` beside itself, so it is
    // listed — "really any journal file with budget-like entries could be used".
    await expect(picker.locator("optgroup")).toHaveCount(1);
    await expect(picker.locator('optgroup[label="Other journals"]')).toHaveCount(1);

    // Save is offered but not possible: there is no file to save OVER yet.
    await expect(page.getByTestId("projection-save")).toBeDisabled();
    await expect(page.getByTestId("projection-save-as")).toBeEnabled();
});

test("projections: the fixture journal is loadable and marked read-only", async ({page}) => {
    // DECISION 5: a file the main journal is parsed from can be READ (the ask
    // wants the active budget file as a default) and can never be saved over.
    await page.goto("/projections");
    await expect(page.getByTestId("projection-file-bar")).toBeVisible();

    await page.getByTestId("projection-file-select").selectOption({label: "sample"});
    await expect(page.getByTestId("projection-read-only")).toContainText("part of your main journal");
    await expect(page.getByTestId("projection-save")).toBeDisabled();
    // The list is still there, still projecting, just from a different source.
    await expect(page.getByTestId("projection-cash")).toBeVisible();
});

test("projections: Save as shows the path it would write, and cancels without writing", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-file-bar")).toBeVisible();

    await page.getByTestId("projection-save-as").click();
    await expect(page.getByTestId("projection-save-dialog")).toBeVisible();

    // A name with no letters or digits has no file name, and the button says so
    // rather than the server doing it.
    await page.getByTestId("projection-save-name").fill("!!!");
    await expect(page.getByTestId("projection-save-blocker")).toContainText("no letters or digits");
    await expect(page.getByTestId("projection-save-submit")).toBeDisabled();

    // …and a real one previews the exact path, before anything is written.
    await page.getByTestId("projection-save-name").fill("Series A with a hiring ramp");
    await expect(page.getByTestId("projection-save-path")).toContainText("projection-series-a-with-a-hiring-ramp.journal");
    await expect(page.getByTestId("projection-save-submit")).toBeEnabled();

    // Cancelled. NOTHING is written by this suite.
    await page.getByTestId("projection-save-cancel").click();
    await expect(page.getByTestId("projection-save-dialog")).toHaveCount(0);
});

test("projections: every reading downloads as an xlsx workbook", async ({page}) => {
    await page.goto("/projections");
    await expect(page.getByTestId("projection-cash")).toBeVisible();
    for (const [name, slug] of [
        ["Runway", "runway"],
        ["Balance sheet", "balance-sheet"],
        ["Income statement", "income-statement"],
        ["Cash flow", "cash-flow"],
        ["Accounts", "accounts"],
        ["Journal", "journal"],
    ] as const) {
        await page.getByRole("tab", {name}).click();
        const button = page.getByRole("button", {name: `Export ${name} as xlsx`});
        // Accounts and Journal appear once their run lands.
        await expect(button).toBeVisible();
        const [download] = await Promise.all([page.waitForEvent("download"), button.click()]);
        expect(download.suggestedFilename()).toMatch(new RegExp(`^projection-scenario-${slug}-\\d{4}-\\d{2}-\\d{2}-to-\\d{4}-\\d{2}-\\d{2}\\.xlsx$`));
        const path = await download.path();
        const {size} = await import("node:fs").then((fs) => fs.promises.stat(path));
        // An xlsx is a zip: never empty, and starts "PK".
        expect(size).toBeGreaterThan(1000);
        const head = await import("node:fs").then((fs) => fs.promises.readFile(path).then((bytes) => bytes.subarray(0, 2).toString()));
        expect(head).toBe("PK");
    }
});

// ---------------------------------------------------------------------------
// The one test here that WRITES — and only to a scratch COPY.
//
// Turning an entry off is a byte-level promise (it is commented out in place,
// the rest of the file untouched) that only a real save and a real re-read can
// show end to end. So the comments fixture is copied to a scratch name beside
// the main journal, written there, and the copy is deleted in `finally`,
// whatever happens. No committed fixture is ever written.
// ---------------------------------------------------------------------------

test("projections: an entry turned off is saved commented out, and reloads turned off", async ({page}) => {
    const fs = await import("node:fs");
    const path = await import("node:path");
    const fixtures = path.resolve(import.meta.dirname, "../../fixtures");
    const id = "projection-e2e-scratch-comments.journal";
    const scratch = path.join(fixtures, id);
    fs.copyFileSync(path.join(fixtures, "projections-parity/comments.journal"), scratch);
    try {
        await page.addInitScript(
            ([url, token, remembered]) => {
                localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, lastProjectionId: remembered}));
            },
            [API_URL, API_TOKEN, id]
        );
        await page.goto("/projections");
        const salary = page.getByTestId("projection-entry").filter({hasText: "salary"}).first();
        await expect(salary).toBeVisible();
        // The file's own pieces: its headings, its turned-off alternative, its block comment.
        await expect(page.locator('[data-testid="projection-entry"][data-style="section"]')).toHaveCount(2);
        await expect(page.locator('[data-testid="projection-entry"][data-disabled="true"]')).toHaveCount(3);
        await expect(page.locator('[data-testid="projection-entry"][data-style="block"]')).toHaveCount(1);

        await salary.getByTestId("row-menu-trigger").click();
        await page.getByTestId("row-menu").getByRole("menuitem", {name: "Turn off"}).click();
        await expect(salary).toHaveAttribute("data-disabled", "true");
        await page.getByTestId("projection-save").click();
        await expect(page.getByTestId("projection-dirty")).toHaveCount(0);

        // In the file: commented out, its attached comment and its own comments kept.
        const text = fs.readFileSync(scratch, "utf8");
        expect(text).toContain("; Salary, paid on the last working day.\n; ~ monthly  salary  ; employer: acme\n;     revenues:salary");
        expect(text).toContain(";;;;;;;;;;;;;;;;;;;;;;\n;; Operational expenses\n");

        await page.reload();
        const reloaded = page.getByTestId("projection-entry").filter({hasText: "salary"}).first();
        await expect(reloaded).toHaveAttribute("data-disabled", "true");
        await expect(page.locator('[data-testid="projection-entry"][data-disabled="true"]')).toHaveCount(4);
    } finally {
        fs.rmSync(scratch, {force: true});
    }
});

// ---------------------------------------------------------------------------
// Compare vs actuals — READ-ONLY
//
// The figures are the engine's (pinned by projection_endpoints.rs and the
// hledger parity suite); this checks the box drives every reading, the URL,
// the Δ arithmetic as rendered, and the download's name.
// ---------------------------------------------------------------------------

/** A rendered money cell as a number: `$-1,234.56` → -1234.56. */
/**
 * The first currency amount in a cell. A multi-commodity cell's text runs its
 * amounts together ("$213,925.51" then "5.0 GLD"), so only the leading
 * `$`-amount is the valued figure.
 */
function money(text: string | null): number {
    const found = /([-−]?)\$([\d,]+(?:\.\d+)?)/.exec(text ?? "");
    if (found === null) return Number.NaN;
    return (found[1] === "" ? 1 : -1) * Number(found[2]!.replaceAll(",", ""));
}

test("projections: Compare vs actuals sets the actual periods beside the projection made on their first day", async ({page}) => {
    await page.goto("/projections?tab=is&lookback=3");
    await expect(page.getByTestId("projection-is")).toBeVisible();

    // 1. Tick the box: the URL records it.
    const box = page.getByTestId("projection-compare");
    await expect(box).toBeEnabled();
    await box.check();
    await expect(page).toHaveURL(/compare=1/);
    await expect(page.getByTestId("projection-compare-hint")).toContainText("Re-runs this scenario from");

    // 2. The income statement: 3 actual + 3 as projected, then Δ and Δ%, no Total.
    const is = page.getByTestId("projection-is");
    await expect(is.getByTestId("projected-label").first()).toContainText("As projected from");
    await expect(is.getByTestId("projected-band").first()).toContainText("Actual");
    await expect(is.getByTestId("difference-label").first()).toHaveText("Difference");
    const heads = is.locator("thead").first().locator("tr:not([data-testid]) th");
    await expect(heads).toHaveCount(1 + 6 + 2);
    await expect(heads.nth(7)).toHaveText("Δ");
    await expect(heads.nth(8)).toHaveText("Δ%");
    await expect(is.locator("thead th", {hasText: /^Total$/})).toHaveCount(0);
    const net = page.getByTestId("is-net-income");
    await expect(net.locator('[data-column="delta"]')).toHaveCount(1);
    await expect(net.locator('[data-column="delta-pct"]')).toHaveCount(1);

    // 3. The balance sheet: Total Equity's Δ (= net worth) is the last actual
    //    column minus the last as-projected one, as the screen prints them.
    await page.getByRole("tab", {name: "Balance sheet"}).click();
    const equity = page.getByTestId("bs-summary").locator("tr", {hasText: "Total Equity"}).first();
    const cells = equity.locator("td");
    const lastActual = money(await cells.nth(2).textContent());
    const lastProjected = money(await cells.nth(5).textContent());
    const delta = money(await equity.locator('[data-column="delta"]').textContent());
    // Each printed figure is rounded to the cent on its own, so the printed Δ
    // can differ from the printed operands' difference by a cent.
    expect(Math.abs(delta - (lastActual - lastProjected))).toBeLessThanOrEqual(0.011);

    // 4. The runway: two legended lines and the sentence.
    await page.getByRole("tab", {name: "Runway"}).click();
    const legend = page.getByTestId("projection-cash-chart-legend");
    await expect(legend).toContainText("Actual");
    await expect(legend).toContainText("As projected from");
    await expect(page.getByTestId("projection-runway")).toContainText(/^\s*Cash at the end of/);

    // 6. The Journal reading is the as-projected run's.
    await page.getByRole("tab", {name: "Journal"}).click();
    await expect(page.getByTestId("forecast-journal-heading")).toContainText("Generated as if projected on");

    // 7. The download says it is a comparison.
    const button = page.getByRole("button", {name: "Export Journal as xlsx"});
    await expect(button).toBeVisible();
    await page.getByRole("tab", {name: "Income statement"}).click();
    const exportIs = page.getByRole("button", {name: "Export Income statement as xlsx"});
    await expect(exportIs).toBeVisible();
    const [download] = await Promise.all([page.waitForEvent("download"), exportIs.click()]);
    expect(download.suggestedFilename()).toContain("-compare-");
    // The URL mirror is debounced: wait for it to record the Income statement
    // tab, or the reload below reopens the Journal reading.
    await expect(page).toHaveURL(/tab=is/);

    // 5. A reload keeps comparing; Actuals 0 disables the box and brings the
    //    forward columns back; Actuals 2 compares again over 4 columns.
    await page.reload();
    await expect(page.getByTestId("projection-compare")).toBeChecked();
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toContainText("As projected from");
    await page.getByLabel("Actual periods before the projection").fill("0");
    await page.getByLabel("Actual periods before the projection").blur();
    await expect(page.getByTestId("projection-compare")).toBeDisabled();
    await expect(page.getByTestId("projection-compare-hint")).toHaveText("Set Actuals to 1 or more to compare");
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toHaveText("Projected");
    await page.getByLabel("Actual periods before the projection").fill("2");
    await page.getByLabel("Actual periods before the projection").blur();
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toContainText("As projected from");
    await expect(page.getByTestId("projection-is").locator("thead").first().locator("tr:not([data-testid]) th")).toHaveCount(1 + 4 + 2);
});

test("projections: a comparison too wide for the page says it scrolls, and the chevron scrolls it", async ({page}) => {
    // Three actual months fit the 1280px page on the comparison's tighter
    // template: nothing to scroll, so no indicator.
    await page.goto("/projections?tab=is&lookback=3&compare=1");
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toBeVisible();
    await expect(page.getByTestId("is-scroller-right")).toHaveCount(0);

    // Six do not: the right edge fades and offers a chevron, which scrolls
    // the statement (not the page) and brings up the left one.
    await page.goto("/projections?tab=is&lookback=6&compare=1");
    await expect(page.getByTestId("projection-is").getByTestId("projected-label").first()).toBeVisible();
    const right = page.getByTestId("is-scroller-right");
    await expect(right).toBeVisible();
    await expect(page.getByTestId("is-scroller-left")).toHaveCount(0);
    await right.click();
    await expect(page.getByTestId("is-scroller-left")).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
});

test("projections: the readings come first, and an account clicked in one lists the scenario entries that post to it", async ({page}) => {
    await page.goto("/projections?tab=accounts");
    const readings = page.getByTestId("projection-accounts");
    await expect(readings.getByTestId("accounts-table")).toBeVisible();
    // The answer above, what makes it below.
    const tabsBox = await page.getByRole("tablist", {name: "Projection report"}).boundingBox();
    const listBox = await page.getByTestId("projection-list-section").boundingBox();
    expect(tabsBox !== null && listBox !== null && tabsBox.y < listBox.y).toBe(true);

    const link = readings.locator('[data-testid="report-account-link"][data-link-account^="expenses:"]').first();
    const account = await link.getAttribute("data-link-account");
    expect(account).not.toBeNull();
    await link.click();
    await expect(page.getByTestId("projection-account-filter")).toHaveAttribute("data-account", account ?? "");
    // Every entry still shown names the account, or an account under it.
    const shown = page.getByTestId("projection-list").locator('[data-testid="projection-entry"]:not([data-kind="comment"])');
    await expect(shown.first()).toBeVisible();
    for (const entry of await shown.all()) await expect(entry).toContainText(account ?? "");
    await expect(page.getByTestId("projection-list-section")).toBeInViewport();

    // Its ✕ shows everything again.
    const filtered = await shown.count();
    await page.getByRole("button", {name: `Stop filtering by ${account}`}).click();
    await expect.poll(() => shown.count()).toBeGreaterThan(filtered);
});

test("projections: a generated transaction's badge goes to the entry that made it", async ({page}) => {
    await page.goto("/projections?tab=journal");
    const origin = page.getByTestId("forecast-origin").first();
    await expect(origin).toBeVisible();
    const key = await page.getByTestId("forecast-entry").first().getAttribute("data-key");
    await origin.click();
    const entry = page.locator(`[data-testid="projection-entry"][data-key="${key}"]`);
    await expect(entry).toHaveAttribute("aria-current", "true");
    await expect(entry).toBeInViewport();
});

test("projections: a yearly rule says what it comes to a month", async ({page}) => {
    await page.goto("/projections");
    // sample.journal's `~ yearly  travel fund` budgets $1,500.00 on expenses:travel.
    const travel = page.locator('[data-testid="projection-entry"][data-key="rule:1"]');
    await expect(travel.getByTestId("entry-monthly")).toContainText("≈ $125.00/mo", {timeout: 20_000});
    await expect(travel.getByTestId("entry-monthly")).toHaveAttribute("title", "Once a year: about $125.00 a month.");
    // A monthly rule adds nothing.
    await expect(page.locator('[data-testid="projection-entry"][data-key="rule:0"]').getByTestId("entry-monthly")).toHaveCount(0);
});

test("projections: Enter on a statement's account hands j and k to the scenario list", async ({page}) => {
    await page.goto("/projections?tab=bs");
    const sheet = page.getByTestId("projection-bs");
    // Groups start closed: the first group, opened, then its first account.
    await expect(sheet.locator("[data-bs-row]").first()).toBeVisible();
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    await page.keyboard.press("j");
    const current = sheet.locator("[aria-current='true']");
    const account = await current.getAttribute("data-account");
    expect(account).not.toBeNull();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("projection-account-filter")).toHaveAttribute("data-account", account ?? "");

    // Now the list's: `j` puts its cursor on an entry, and the page stays on the list.
    await page.keyboard.press("j");
    await expect(page.getByTestId("projection-list").locator('[data-testid="projection-entry"][aria-current="true"]')).toHaveCount(1);
    await expect(page.getByTestId("projection-list-section")).toBeInViewport();
    await expect(current).toHaveAttribute("data-account", account ?? "");
});
