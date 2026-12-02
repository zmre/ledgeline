// docs/budget.md — a single top-level page, so its images are
// docs/images/budget-*.png. Engine: the staged copy of fixtures/sample.journal,
// whose `~ monthly household budget` (groceries, restaurants, electric, fuel,
// subscriptions) and `~ yearly travel fund` give a full table with bars under,
// near and over their goals, and leave rent, taxes and income for the
// "Not budgeted" section.
//
// The default view: the year to date at the pinned 2026-07-08. It holds the
// Munich trip, whose lodging and breakfast are in EUR; the engine values them
// in dollars at the span's last day, so travel and restaurants draw bars like
// every other row: subscriptions over, groceries and electric close to their
// goals, restaurants, fuel and travel under.
import {annotate, expect, shot, test} from "./harness";

const SECTION = "budget";

test.use({journal: "sample"});

test.beforeEach(async ({page}) => {
    await page.goto("/budget");
    await expect(page.getByTestId("budget-table-expense").getByText("expenses:food:groceries", {exact: true}).first()).toBeVisible();
});

test("overview", async ({page}) => {
    await shot(page, SECTION, "overview");
});

test("bars", async ({page}) => {
    // The Expenses table: one row per budgeted account, the Total under them.
    // The tall line on each bar is the goal, the small tick where spending
    // "should" be by today.
    const table = page.getByTestId("budget-table-expense");
    const drawn = await annotate(page, [{kind: "box", target: table.getByTestId("budget-remaining").first(), pad: 4}]);
    await shot(page, SECTION, "bars", {clip: [table, drawn], padding: 10});
});

test("goals", async ({page}) => {
    const heading = page.getByRole("heading", {name: "Budget goals"});
    await heading.scrollIntoViewIfNeeded();
    const section = heading.locator("xpath=ancestor::section[1]");
    await shot(page, SECTION, "goals", {clip: (await section.count()) > 0 ? section : heading, padding: 10});
});
