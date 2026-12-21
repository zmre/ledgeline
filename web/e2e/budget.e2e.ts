// The Budget tab: its own top-level route since the editor landed, serving the
// bars and the goals from one page.
//
// # Why nothing here writes
//
// The e2e engine is launched over `fixtures/sample.journal` with editing
// enabled, and a budget goal lives IN that journal — there is no scratch file to
// redirect a save into, the way `imports.e2e.ts` redirects a rules-file save.
// A spec that added a goal would rewrite a committed fixture that five other
// specs assert exact numbers from, leave the working tree dirty, and stop being
// idempotent the second time it ran.
//
// So the write path has no e2e, deliberately, and is covered instead by
// `crates/ledgeline-server/tests/budget_endpoints.rs` — twenty-three tests over
// a temp journal, asserting the written BYTES, which is a stronger check than
// clicking a button and reading a bar. What this spec is for is the half that
// only exists in the browser: that the tab is reachable, that the old URL still
// works, and that the empty state offers the right next step.
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

// The settings store keeps ONE key holding both halves. Seeding two separate
// keys leaves the app with no server, and the first-run "Connect to hledger-web"
// modal then overlays the page and swallows every click.
test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW); // so "This year" is a fixed year
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

// `exact`, because Playwright's label matching is substring-and-case-insensitive
// by default: a bare "To" also matches "Connect to hledger-web" and "Access
// token (Ledgeline)". Pinning it keeps the locator honest even when something
// else is on screen.
const dateField = (page: Page, label: "From" | "To") => page.getByLabel(label, {exact: true});

test("budget: is a top-level tab, not a report tab", async ({page}) => {
    await page.goto("/");
    await page.getByRole("link", {name: "Budget"}).click();
    await expect(page).toHaveTitle("Ledgeline — Budget");
    await expect(page.getByRole("heading", {name: "Budget", exact: true})).toBeVisible();

    // And it is gone from the Reports strip, which is the other half of the move.
    await page.getByRole("link", {name: "Reports"}).click();
    await expect(page.getByRole("tab", {name: "Balance Sheet"})).toBeVisible();
    await expect(page.getByRole("tab", {name: "Budget"})).toHaveCount(0);
});

test("budget: a bookmarked ?tab=budget URL is forwarded, keeping its range", async ({page}) => {
    // Budget was a report tab for several releases. A link somebody saved then
    // must not quietly land on Insights, which is where an unknown `tab` value
    // otherwise falls back to.
    await page.goto("/reports?tab=budget&from=2026-01-01&to=2026-06-30&depth=2");
    await expect(page).toHaveTitle("Ledgeline — Budget");
    await expect(page).toHaveURL(/\/budget\?/);
    await expect(dateField(page, "From")).toHaveValue("2026-01-01");
    await expect(dateField(page, "To")).toHaveValue("2026-06-30");
});

test("budget: the period presets drive the range and the URL", async ({page}) => {
    await page.goto("/budget");
    await page.getByRole("button", {name: "This year"}).click();
    await expect(dateField(page, "From")).toHaveValue(/^\d{4}-01-01$/);
    await expect(dateField(page, "To")).toHaveValue(/^\d{4}-12-31$/);
    await expect(page).toHaveURL(/from=\d{4}-01-01&to=\d{4}-12-31/);
});

test("budget: the gaps section starts collapsed and is not fetched until it is opened", async ({page}) => {
    // Collapsed is not just a default: the disclosure is what GATES the request,
    // so a section nobody opens costs nothing on a page that already refetches
    // its report on every control change.
    const requests: string[] = [];
    page.on("request", (request) => {
        if (request.url().includes("/api/budget/gaps")) requests.push(request.url());
    });

    await page.goto("/budget");
    const section = page.getByTestId("budget-gaps");
    await expect(section).toBeVisible();
    await expect(section).toContainText("Not budgeted");

    // The checkbox daisyUI's `collapse` is driven by — unchecked means shut.
    const toggle = section.getByRole("checkbox", {name: "Toggle what is not budgeted"});
    await expect(toggle).not.toBeChecked();
    await expect(page.getByTestId("budget-gaps-headline")).toHaveCount(0);
    expect(requests).toEqual([]);

    await toggle.check();
    // `sample.journal`'s `~` rules budget food, electric, fuel, subscriptions
    // and travel only, so rent, taxes and income are gaps — the section is the
    // one place that shows them.
    await expect(page.getByTestId("budget-gaps-headline")).toBeVisible();
    await expect(section).toContainText("Unbudgeted expenses");
    await expect(section).toContainText("expenses:housing");
    expect(requests.length).toBeGreaterThan(0);
});

test("budget: EUR spending stays EUR as recorded, and Show in $ values it on its own date", async ({page}) => {
    // The default view is the year to date, 2026-01-01 to the pinned
    // 2026-07-08, which holds the sample's Munich trip: $412.80 of flights
    // beside 210,00 EUR of lodging, and 18,75 EUR among the restaurants. As
    // recorded (`hledger bal --budget -b 2026-01-01 -e 2026-07-09`) the EUR
    // stays EUR, so neither row has a verdict and each says so.
    await page.goto("/budget");
    const table = page.getByTestId("budget-table-expense");
    const row = (account: string) => table.getByTestId("budget-row").filter({has: page.getByText(account, {exact: true})});

    const travel = row("expenses:travel");
    await expect(travel).toContainText("$412.80");
    await expect(travel).toContainText("EUR");
    await expect(travel.getByTestId("budget-remaining")).toHaveText("EUR not converted");
    await expect(travel.getByTestId("budget-bar-fill")).toHaveCount(0);

    // Show in $: each EUR posting valued at its own date, as
    // `hledger bal --budget --value=then,$ --infer-market-prices -b 2026-01-01
    // -e 2026-07-09` prints them: travel $654.30, restaurants $381.69.
    await page.getByTestId("commodities").locator("summary").click();
    await page.getByTestId("commodities-show-in-$").check();
    await expect(page.getByTestId("commodities-label")).toHaveText("In $");
    await expect(travel.getByTestId("budget-bar-fill")).toBeVisible();
    await expect(travel).toContainText("$654.30");
    await expect(travel).not.toContainText("EUR");
    await expect(travel.getByTestId("budget-remaining")).toHaveText("$845.70 left");

    const restaurants = row("expenses:food:restaurants");
    await expect(restaurants.getByTestId("budget-bar-fill")).toBeVisible();
    await expect(restaurants).toContainText("$381.69");
    await expect(restaurants).not.toContainText("EUR");

    // Back to As recorded, so the remembered choice does not reach other tests.
    await page.getByTestId("commodities-show-in-recorded").check();
    await expect(page.getByTestId("commodities-label")).toHaveText("As recorded");
});

// The engine serving `fixtures/saas/startup.journal` on :5094 (see
// playwright.config.ts), because `fixtures/sample.journal` now carries `~`
// goals and so never shows the empty state. startup.journal declares no `~`
// rules and includes nothing that does. That engine serves the fixture in
// place, which is safe only because nothing here writes: the offer below is
// read, never clicked. startupMetrics.e2e.ts shares the engine the same way.
const NO_GOALS_API_URL = "http://127.0.0.1:5094";

test("budget: a journal with no goals offers to start one, and says exactly what it will do", async ({page}) => {
    // A journal with no `~` rules is the state every new user opens the tab in
    // — and the one where getting the wording wrong costs the most, because
    // the button writes two files. This init script runs after beforeEach's,
    // so it repoints the SPA at the goal-less engine.
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [NO_GOALS_API_URL, API_TOKEN]
    );
    await page.goto("/budget");

    const empty = page.getByTestId("no-goals");
    await expect(empty).toBeVisible();
    await expect(empty).toContainText("No budget goals yet");

    const create = page.getByTestId("create-budget-file");
    await expect(create).toBeVisible();
    await expect(create).toContainText("budget.journal");
    // The offer names both effects — the new file AND the include line — before
    // it is taken. Deliberately not clicked: see the header.
    await expect(empty).toContainText("include");

    // The bars render alongside, and say the same thing in their own words.
    await expect(page.getByTestId("budget-empty")).toBeVisible();
});

test("budget: a single goal's dialog offers Remove and a period picker", async ({page}) => {
    // The case that had no way out: a row backed by ONE goal opens the goal
    // dialog straight away, and that dialog used to offer neither. Nothing is
    // saved here (see the header); `budget_endpoints.rs` covers the writes.
    await page.goto("/budget");
    await page.getByRole("button", {name: "Edit budget for expenses:travel"}).click();

    const modal = page.getByTestId("goal-modal");
    await expect(modal).toBeVisible();
    const period = modal.getByLabel("How often");
    await expect(period).toHaveValue("yearly");
    const destination = modal.getByTestId("goal-destination");
    await expect(destination).toHaveText(/^Saved in sample\.journal · line \d+ · “travel fund”$/);
    await period.selectOption("monthly");
    await expect(destination).toHaveText("Moves to a new ~ monthly rule “travel fund” at the end of sample.journal");
    await expect(modal.getByTestId("goal-duplicate")).toHaveCount(0);

    await modal.getByTestId("goal-remove").click();
    await expect(modal.getByTestId("goal-confirm-remove")).toBeVisible();
    await modal.getByRole("button", {name: "Keep"}).click();
    await expect(modal.getByTestId("goal-confirm-remove")).toHaveCount(0);

    await modal.getByRole("button", {name: "Cancel"}).click();
    await expect(modal).toHaveCount(0);
});
