// The filter over the Reports tabs, Holdings and Budget: one field that stays
// put, and stays on, as you move between them.
//
// Read-only, over the shared engine on 5099. What the field suggests and what a
// filter picks are covered by the engine's tests and by the component tests;
// these are the parts that need a real browser: focus, the sticky line, a real
// navigation and a real reload.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

const field = (page: Page) => page.getByTestId("report-filter-field");
const status = (page: Page) => page.getByTestId("report-filter-status");

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token}));
        },
        [API_URL, API_TOKEN]
    );
});

/** Go to a page by its keys, which moves inside the app: `page.goto` would start it again. */
async function go(page: Page, key: string): Promise<void> {
    await page.keyboard.press("g");
    await page.keyboard.press(key);
}

test("a filter picked from a plain word stays on across every tab and page, and a reload", async ({page}) => {
    await page.goto("/reports?tab=is");
    await expect(page.getByRole("tab", {name: "Balance Sheet"})).toBeVisible();
    await expect(field(page)).toHaveValue("");
    await expect(status(page)).toHaveText("");

    await page.keyboard.press("/");
    await expect(field(page)).toBeFocused();
    await page.keyboard.type("safew");
    await page
        .getByRole("option", {name: /Safeway/})
        .first()
        .click();
    // Followed by a space, ready for another word; a reload brings it back without.
    const picked = /^payee:safeway ?$/i;
    await expect(field(page)).toHaveValue(picked);
    await expect(status(page)).toContainText("Filtered by");
    await expect(page).toHaveURL(/[?&]q=/);

    await page.keyboard.press("Escape");
    for (const tab of await page.getByRole("tab").all()) {
        await tab.click();
        await expect(tab).toHaveAttribute("aria-selected", "true");
        await expect(field(page)).toHaveValue(picked);
        await expect(status(page)).toContainText("Filtered by");
    }

    await go(page, "h");
    await expect(page).toHaveURL(/\/holdings/);
    await expect(field(page)).toHaveValue(picked);
    await go(page, "b");
    await expect(page).toHaveURL(/\/budget/);
    await expect(field(page)).toHaveValue(picked);
    await go(page, "j");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await go(page, "r");
    await expect(page).toHaveURL(/\/reports/);
    await expect(field(page)).toHaveValue(picked);

    await page.reload();
    await expect(field(page)).toHaveValue(picked);
    await expect(status(page)).toContainText("Filtered by");
});

test("a new launch starts unfiltered", async ({page}) => {
    await page.goto("/reports?tab=is&q=payee%3Asafeway");
    await expect(status(page)).toContainText("Filtered by");

    await page.goto("/reports?tab=is");

    await expect(page.getByTestId("is-section-opex")).toBeVisible();
    await expect(field(page)).toHaveValue("");
    await expect(status(page)).toHaveText("");
});

test("one key or one click clears it", async ({page}) => {
    await page.goto("/reports?tab=is&q=payee%3Asafeway");
    await expect(status(page)).toContainText("Filtered by");
    await page.keyboard.press("\\");
    await expect(field(page)).toHaveValue("");
    await expect(status(page)).toHaveText("");
    await expect(page).not.toHaveURL(/[?&]q=/);

    await page.goto("/reports?tab=is&q=payee%3Asafeway");
    await status(page).getByRole("button", {name: "Clear"}).click();
    await expect(field(page)).toHaveValue("");
    await expect(status(page)).toHaveText("");
});

test("a figure opens the journal on exactly what it counted", async ({page}) => {
    await page.goto("/reports?tab=is&from=2026-01-01&to=2026-06-30&interval=total&q=payee%3Asafeway");
    const food = page.locator('[data-is-row="opex/Food"]');
    await expect(food).toContainText("$390.08");

    // Down to Food, open it, down to Groceries, open that in the journal.
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    await page.keyboard.press("j");
    await expect(page.locator("[data-is-row][aria-current='true']")).toContainText("$390.08");
    await page.keyboard.press("Enter");

    const chip = page.getByTestId("report-filter-chip");
    await expect(chip).toContainText("payee:safeway");
    await expect(page.locator("tbody tr[data-txn]")).toHaveCount(2);
    await expect(page.locator("footer")).toContainText("2 transactions");
    await expect(page.locator("footer")).toContainText("$-390.08");

    // The chip comes off by itself, and the rest of the account's entries show.
    await page.keyboard.press("\\");
    await expect(chip).toHaveCount(0);
    await expect(page.locator("footer")).not.toContainText("2 transactions");
});

test("Holdings and Budget give no figures for a payee, and say why", async ({page}) => {
    await page.goto("/holdings?q=payee%3Asafeway");
    await expect(page.getByTestId("filter-not-applied")).toBeVisible();
    await expect(page.getByTestId("holdings-table")).toHaveCount(0);

    await go(page, "b");
    await expect(page).toHaveURL(/\/budget/);
    await expect(page.getByTestId("filter-not-applied")).toBeVisible();

    // A filter on accounts or on a stock does narrow holdings.
    await go(page, "h");
    await page.keyboard.press("/");
    await field(page).fill("acct:broker");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("holdings-table")).toBeVisible();
    await expect(page.getByTestId("filter-not-applied")).toHaveCount(0);
});

test("Holdings finds a stock by its name or its symbol, and shows its own figures", async ({page}) => {
    await page.goto("/holdings");
    const rows = page.getByTestId("holdings-table").locator("tbody tr");
    const apple = rows.filter({hasText: "Apple Inc."});
    await expect(apple).toHaveCount(1);
    const unfiltered = await apple.innerText();

    await page.keyboard.press("/");
    await page.keyboard.type("apple");
    await page.getByRole("option", {name: /Apple Inc\. · AAPL/}).click();
    await expect(field(page)).toHaveValue(/^cur:AAPL ?$/);
    await expect(rows.filter({hasText: "Vanguard"})).toHaveCount(0);
    expect(await apple.innerText()).toBe(unfiltered);
    await expect(page.getByTestId("filter-not-applied")).toHaveCount(0);

    // A plain word is enough, and the line says what it found.
    await page.keyboard.press("/");
    await field(page).fill("vanguard");
    await page.keyboard.press("Enter");
    await expect(rows.filter({hasText: "Vanguard"})).toHaveCount(1);
    await expect(apple).toHaveCount(0);
    await expect(field(page)).toHaveValue("vanguard");
    await expect(page.getByTestId("report-filter-found")).toHaveText("Found by stock: Vanguard Total Market · VTI");

    // On Reports the same word is an account's name, and no account has it.
    await page.keyboard.press("Escape");
    await go(page, "r");
    await expect(page).toHaveURL(/\/reports.*q=vanguard/);
    await expect(field(page)).toHaveValue("vanguard");
    await expect(page.getByRole("button", {name: "Show Vanguard Total Market · VTI instead"})).toBeVisible();
    await expect(page.getByTestId("report-filter-found")).toHaveCount(0);
});

test("Projections ignores the filter, and says so", async ({page}) => {
    await page.goto("/reports?tab=is&q=payee%3Asafeway");
    await expect(status(page)).toContainText("Filtered by");
    await go(page, "p");
    await expect(page).toHaveURL(/\/projections/);
    await expect(page.getByTestId("projections-unfiltered")).toBeVisible();
    await expect(field(page)).toHaveCount(0);
});

test("a filter that can't be read says why and leaves the figures as they were", async ({page}) => {
    await page.goto("/reports?tab=is&from=2026-01-01&to=2026-06-30&interval=total");
    await expect(page.getByTestId("is-section-opex")).toBeVisible();
    await page.keyboard.press("/");
    await page.keyboard.type("date:2026");
    // Nothing is said halfway through a word…
    await expect(status(page)).toHaveText("");
    await page.keyboard.press("Enter");
    // …only once it is asked for.
    await expect(status(page)).toContainText("Still showing everything.");
    await expect(page.getByTestId("outdated-figures")).toBeVisible();
    await expect(page.getByTestId("is-section-opex")).toBeVisible();
});

test("the line that says a report is filtered stays in view as the page scrolls", async ({page}) => {
    await page.setViewportSize({width: 1200, height: 500});
    await page.goto("/reports?tab=insights&q=expenses");
    await expect(page.getByTestId("insights-dashboard")).toBeVisible();
    await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
    await expect(status(page)).toBeInViewport();
});

test("on a phone the empty field folds into a button, and stays open while it filters", async ({page}) => {
    await page.setViewportSize({width: 390, height: 844});
    await page.goto("/reports?tab=is");
    await expect(page.getByTestId("is-section-opex")).toBeVisible();
    await expect(field(page)).toBeHidden();

    await page.getByTestId("report-filter-open").click();
    await expect(field(page)).toBeFocused();
    await page.keyboard.type("payee:safeway");
    await page.keyboard.press("Enter");
    await expect(status(page)).toContainText("Filtered by");
    await expect(field(page)).toBeVisible();

    await page.keyboard.press("Escape");
    await page.keyboard.press("\\");
    await expect(field(page)).toBeHidden();
});
