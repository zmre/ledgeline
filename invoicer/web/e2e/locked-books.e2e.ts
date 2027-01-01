// The invoicer's books in a protected file, against :5191 (a made-up world,
// scripts/stage-locked-books.sh, staged fresh per run): unlock, then Lock
// Books from an editing page, where a save that fails keeps the edit and the
// books open, and one that works locks them. Then books that are open elsewhere.
//
// Loads the SPA the server embeds. A binary given by $LEDGELINE_INVOICER_BIN
// has no fakes, so the config starts no such server for it.

import {expect, test, type Page} from "@playwright/test";
import {MadeUpWorld, PASSWORD} from "../../../packages/ui/src/lockedBooks/madeUpWorld";
import {API_TOKEN, LOCKED_SERVER_URL, LOCKED_WORLD} from "../playwright.config";

const world = new MadeUpWorld(LOCKED_WORLD);
const CATALOG = "invoices/catalog.md";
const FULL = "There's no room left in this protected file, so nothing was saved. Your change is still here.";

test.skip(process.env.LEDGELINE_INVOICER_BIN !== undefined, "this binary has no made-up protected files (needs --features test-fakes)");
test.use({baseURL: LOCKED_SERVER_URL});
test.describe.configure({mode: "serial"});

async function unlock(page: Page): Promise<void> {
    await expect(page.getByTestId("unlock-password")).toBeFocused();
    await page.keyboard.type(PASSWORD);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("lock-books").filter({visible: true})).toBeVisible();
}

test("the books open with their password", async ({page}) => {
    await page.goto(`/app/#token=${API_TOKEN}`);
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    await unlock(page);
    await expect(page.getByRole("heading", {name: "Home"})).toBeVisible();
});

test("a save that fails keeps the edit, and one that works locks the books", async ({page}) => {
    await page.goto(`/app/catalog#token=${API_TOKEN}`);
    const description = page.getByLabel("Row 1 description");
    await description.fill("Principal architect hours");

    await page.route(/\/api\/catalog\//, (route) =>
        route.request().method() === "GET" ? route.fallback() : route.fulfill({status: 500, json: {error: FULL}})
    );
    await page.getByTestId("lock-books").filter({visible: true}).click();
    await expect(page.getByTestId("lock-question")).toContainText("the catalog");
    await page.getByTestId("lock-save").click();
    await expect(page.getByTestId("lock-question")).toBeHidden();
    await expect(page.getByText(FULL)).toBeVisible();
    await expect(description).toHaveValue("Principal architect hours");
    expect(world.isLocked).toBe(false);

    await page.unrouteAll();
    await page.getByTestId("lock-books").filter({visible: true}).click();
    await page.getByTestId("lock-save").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
    expect(world.read(CATALOG)).toContain("Principal architect hours");
});

test("books that are open elsewhere open with no password, and lock from here", async ({page}) => {
    world.openElsewhere();
    await page.goto(`/app/#token=${API_TOKEN}`);
    await expect(page.getByRole("heading", {name: "Home"})).toBeVisible();
    await expect(page.getByTestId("unlock-page")).toBeHidden();
    await page.getByTestId("lock-books").filter({visible: true}).click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
});
