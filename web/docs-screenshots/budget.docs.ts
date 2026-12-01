// docs/budget.md — a single top-level page, so its images are
// docs/images/budget-*.png. Engine: the staged copy of fixtures/sample.journal,
// whose `~ monthly household budget` (groceries, restaurants, electric, fuel,
// subscriptions) and `~ yearly travel fund` give a full table with bars under,
// near and over their goals, and leave rent, taxes and income for the
// "Not budgeted" section.
//
// The range is January to May 2026, not the default year to date: June and
// July hold the sample's Munich trip, whose restaurant and hotel spending is in
// EUR, and a row in two commodities draws no bar at all. January to May is all
// dollars, so every row has a bar: subscriptions over, groceries and electric
// at their goals, restaurants and fuel under, and the yearly travel fund not
// yet touched.
import {annotate, expect, shot, test} from "./harness";

const SECTION = "budget";

test.use({journal: "sample"});

test.beforeEach(async ({page}) => {
    await page.goto("/budget?from=2026-01-01&to=2026-05-31");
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
