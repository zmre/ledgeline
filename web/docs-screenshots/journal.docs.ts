// docs/journal/ — the journal view, its filter bar, the editor, the problems
// drawer and the export. Engine: the staged copy of fixtures/sample.journal.
import type {Page} from "@playwright/test";
import {annotate, around, expect, finishMotion, shot, test} from "./harness";

const SECTION = "journal";

// The Insights panel otherwise fills the 800px viewport above the table.
test.use({settings: {insightsOpen: false}});

test.beforeEach(async ({page}) => {
    await page.goto("/");
    await expect(page.locator("footer")).toContainText("37 transactions");
    await expect(page.locator("tbody tr").first()).toBeVisible();
});

const accountsSummary = (page: Page) => page.locator("summary").filter({hasText: "Accounts"});

test("overview", async ({page}) => {
    await shot(page, SECTION, "overview");
});

test("filter bar: account picker and date range", async ({page}) => {
    // A real filter in place, so the chips row shows what the filter does.
    await accountsSummary(page).click();
    await page.getByRole("checkbox", {name: "expenses", exact: true}).check();
    await page.keyboard.press("Escape");
    await expect(page.getByLabel("Search accounts")).toBeHidden();
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());

    const bar = page.getByLabel("From date").locator("xpath=ancestor::div[contains(@class,'rounded-box')][1]");
    const preset = page.locator("summary").filter({hasText: "Last 90 days"});
    const drawn = await annotate(page, [
        {kind: "box", target: await around([preset, page.getByLabel("To date")])},
        {kind: "circle", target: accountsSummary(page)},
    ]);
    await shot(page, SECTION, "filter-bar", {clip: [bar, drawn], padding: 8});
});

test("filter bar: account picker open", async ({page}) => {
    await accountsSummary(page).click();
    const menu = page.getByLabel("Search accounts").locator("xpath=ancestor::div[contains(@class,'dropdown-content')][1]");
    await shot(page, SECTION, "account-picker", {clip: [menu, accountsSummary(page)], padding: 10});
});

test("transaction editor", async ({page}) => {
    // The review card in single mode: Edit details, on the selected row, opens it on the paycheck.
    const row = page.locator("tbody tr").filter({hasText: "Acme"}).first();
    await row.locator("td").first().click();
    await row.getByRole("button", {name: "Edit details"}).click();
    const dialog = page.getByRole("dialog", {name: "Edit transaction"});
    const card = dialog.getByTestId("review-card");
    await expect(card).toBeFocused();
    await expect(dialog.getByTestId("review-details")).toBeVisible();
    await page.mouse.move(2, 2);
    await finishMotion(page);
    await shot(page, SECTION, "transaction-editor", {clip: card, padding: 0});
});

test("problems badge", async ({page}) => {
    const badge = page.getByRole("button", {name: "6 problems"});
    const header = page.locator("header, nav").first();
    const drawn = await annotate(page, [{kind: "circle", target: await around([badge, badge.locator(".indicator-item")]), pad: 0}]);
    const box = await header.boundingBox();
    if (!box) throw new Error("no header");
    // The right-hand end of the navbar: settings, problems, refresh, journal name.
    await shot(page, SECTION, "problems-badge", {clip: [drawn, {x: box.x + box.width - 260, y: box.y, width: 260, height: box.height}], padding: 4});
});

test("problems drawer", async ({page}) => {
    await page.getByRole("button", {name: "6 problems"}).click();
    await expect(page.getByRole("heading", {name: "Problems", exact: true})).toBeVisible();
    await shot(page, SECTION, "problems-drawer");
});

test("export button", async ({page}) => {
    // A menu now (.xlsx or .journal), in the totals footer.
    const menu = page.getByTestId("journal-export-menu");
    const footer = page.locator("footer");
    const drawn = await annotate(page, [{kind: "arrow", target: menu, from: {dx: 230, dy: 0}, label: "Export .xlsx or .journal"}]);
    await shot(page, SECTION, "export-button", {clip: [footer, drawn], padding: 6});
});

test("keyboard help", async ({page}) => {
    // At 800px tall the sheet's top edge sits over the navbar, whose labels
    // show through its translucent border. Taller, it clears the navbar.
    await page.setViewportSize({width: 1280, height: 1000});
    await page.keyboard.press("?");
    const sheet = page.getByTestId("key-help");
    await expect(sheet).toBeVisible();
    await shot(page, SECTION, "keyboard-help", {clip: sheet.locator(".modal-box"), padding: 0});
});

test("running balance", async ({page}) => {
    // Savings pinned over all dates, with the account filter on it. The
    // 2026-04-05 transfer carries the fixture's `= $13,500.00` assertion, so
    // the ✓ mark is in shot; the chip is boxed.
    await page.goto("/?preset=all&acct=assets%3Abank%3Asavings&bal=assets%3Abank%3Asavings");
    await expect(page.getByRole("columnheader", {name: "Balance", exact: true})).toBeVisible();
    await expect(page.getByTestId("running-assertion-ok").first()).toBeVisible();
    const chip = page.getByTestId("running-pin-chip");
    await annotate(page, [{kind: "box", target: chip}]);
    await shot(page, SECTION, "running-balances");
});

test.describe("balance over time", () => {
    // The same pin with Insights open on Balances, so the line
    // that replaces the cash pie sits above the Balance column it agrees with.
    test.use({settings: {insightsOpen: true, insightsTab: "balances"}});

    test("running balance with its line", async ({page}) => {
        await page.goto("/?preset=all&acct=assets%3Abank%3Asavings&bal=assets%3Abank%3Asavings");
        await expect(page.getByRole("columnheader", {name: "Balance", exact: true})).toBeVisible();
        await expect(page.getByTestId("running-assertion-ok").first()).toBeVisible();
        const line = page.getByTestId("balances-line");
        await expect(line.getByTestId("balance-trend").locator("path.lc-path")).toHaveCount(1);
        await finishMotion(page);
        await annotate(page, [{kind: "box", target: line}]);
        await shot(page, SECTION, "running-balances-line");
    });
});

// Posting lines. The list's default rows mode is Auto, so the other
// shots here show it too; these two narrow the dates to a few transactions.
test("posting lines", async ({page}) => {
    // 19–30 June 2026: one-line purchases around the June paycheck, which is
    // not a simple flow, so Auto draws it as a header line and four posting
    // lines (one with its own `*` and the comment "direct deposit confirmed").
    await page.goto("/?from=2026-06-19&to=2026-06-30");
    const salary = page.locator("tbody tr[data-expanded]").filter({hasText: "June salary"});
    await expect(salary).toBeVisible();
    await expect(page.getByTestId("posting-line").first()).toBeVisible();
    const rows = page.locator("tbody tr[data-slot]");
    await shot(page, SECTION, "detail-rows", {clip: [page.locator("thead").first(), rows.last()], padding: 8});
});

test.describe("debit and credit", () => {
    test.use({settings: {insightsOpen: false, journalAmounts: "debitCredit"}});

    test("debit and credit columns", async ({page}) => {
        // 22–28 June 2026, every transaction expanded: the TSLA sale credits
        // its cost ($630.00, the quantity and price in the note) and debits
        // the cash leg's inferred amount in italic; then the paycheck.
        await page.goto("/?from=2026-06-22&to=2026-06-28");
        await expect(page.getByTestId("debit-header")).toBeVisible();
        await expect(page.locator("tbody tr[data-expanded]").filter({hasText: "sell TSLA"})).toBeVisible();
        const rows = page.locator("tbody tr[data-slot]");
        await shot(page, SECTION, "debit-credit", {clip: [page.locator("thead").first(), rows.last()], padding: 8});
    });
});

test("calendar", async ({page}) => {
    // July 2024. 1 July holds four transactions, one a BUY; the
    // list/calendar toggle is boxed.
    await page.setViewportSize({width: 1280, height: 1100});
    await page.goto("/?from=2024-07-01&to=2024-07-31&cal=1");
    const calendar = page.getByTestId("journal-calendar");
    await expect(calendar.getByTestId("calendar-month")).toHaveText("July 2024");
    await expect(page.locator('[data-day="2024-07-01"] [data-testid=calendar-trade]')).toBeVisible();
    const toggle = page.getByRole("group", {name: "Journal view"});
    const drawn = await annotate(page, [{kind: "box", target: toggle}]);
    // The calendar is as tall as the window, so toggle and month never fit
    // together: keep the page where the toggle is, and show the weeks in view.
    const month = await calendar.boundingBox();
    if (month === null) throw new Error("no calendar");
    await shot(page, SECTION, "calendar", {clip: [month, drawn], padding: 8});
});
