// The Activity chart by payee: what it turns to when a search leaves one
// account, and what a bar does to the search.
//
// Read-only, over the shared engine on 5099. The figures are the engine's
// tests' and the controls the component tests'; these are the parts that need a
// real browser: a bar under a pointer, the list it opens, and the title row
// that holds every control at 1200 px.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08

async function openJournal(page: Page, query: string): Promise<void> {
    await page.setViewportSize({width: 1200, height: 800});
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: true, insightsTab: "activity"}));
        },
        [API_URL, API_TOKEN] as const
    );
    await page.goto(`/?preset=all${query === "" ? "" : `&q=${encodeURIComponent(query)}`}`);
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
}

const bars = (page: Page) => page.getByTestId("insights-bars");

test("a search that leaves one account shows its payees, and a bar narrows the search to one", async ({page}) => {
    await openJournal(page, "acct:food");
    await expect(bars(page)).toBeVisible();
    await expect(page.getByRole("button", {name: "Bars"})).toHaveAttribute("aria-pressed", "true");

    // The rest opens to the full list, and closes.
    const shown = await bars(page).getByRole("button").count();
    await bars(page)
        .getByRole("button", {name: /^Other \(\d+ payees\)/})
        .click();
    await expect.poll(() => bars(page).getByRole("button").count()).toBeGreaterThan(shown);
    await bars(page).getByRole("button", {name: "Show fewer"}).click();
    await expect(bars(page).getByRole("button")).toHaveCount(shown);

    await bars(page)
        .getByRole("button", {name: /^Safeway/})
        .click();
    await expect(page).toHaveURL(/payee/);
    await expect(bars(page).getByRole("button")).toHaveCount(1);
    await expect(bars(page).getByRole("button")).toContainText("100%");
    await expect(page.locator("tbody tr[data-txn]").first()).toContainText("Safeway");
});

test("grouping is a choice, and the controls stay on one line at 1200 px", async ({page}) => {
    await openJournal(page, "");
    await expect(page.getByTestId("insights-pie")).toBeVisible();
    const controls = page.getByTestId("insights-controls");
    const height = (await controls.boundingBox())?.height;
    await controls.getByRole("button", {name: "Line"}).click();
    await expect(page.getByTestId("insights-line")).toBeVisible();
    expect((await controls.boundingBox())?.height).toBe(height);

    await controls.getByLabel("Group by").selectOption("payee");
    await expect(bars(page)).toBeVisible();
    await expect(controls.getByLabel("Chart mode")).toHaveCount(0);
    await controls.getByLabel("Group by").selectOption("account");
    await expect(page.getByTestId("insights-line")).toBeVisible();
});
