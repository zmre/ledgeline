// A folder in a protected file, against :5190 (the `editor` fixture in a
// made-up world, scripts/stage-locked-books.sh, staged fresh per run): unlock,
// a drive that goes away under the block editor, Lock Books saving the block
// first, and books that are open elsewhere.

import {expect, test, type Page} from "@playwright/test";
import {MadeUpWorld, PASSWORD} from "../../../packages/ui/src/lockedBooks/madeUpWorld";
import {API_TOKEN, HAS_LOCKED_SERVER, LOCKED_SERVER_URL, LOCKED_WORLD} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const world = new MadeUpWorld(LOCKED_WORLD);
const REPORT = "reports/edit-me.md";
const COMMAND = "bal expenses -M -b 2026-10 -e 2026-12";

test.skip(!HAS_LOCKED_SERVER, "this binary has no made-up protected files (needs --features test-fakes)");
test.describe.configure({mode: "serial"});

async function unlock(page: Page): Promise<void> {
    await expect(page.getByTestId("unlock-password")).toBeFocused();
    await page.keyboard.type(PASSWORD);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-page")).toBeHidden();
}

test("the folder opens with its password, and a report's edit outlives its drive", async ({page}) => {
    // Under the unlock page: the bars are there, with no folder named yet.
    await page.goto(`${LOCKED_SERVER_URL}/app/#token=${API_TOKEN}`);
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    await unlock(page);
    await expect(page.getByTestId("lock-books")).toBeVisible();

    await openApp(page, LOCKED_SERVER_URL, REPORT);
    await blocksRendered(page);
    await reportFrame(page).locator("body").press("Escape");
    await page.keyboard.press("j");
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveAttribute("data-ordinal", "0");
    await page.keyboard.press("e");
    const source = page.getByTestId("raw-source");
    await source.fill(COMMAND);

    world.pullOut();
    await expect(page.getByTestId("unlock-gone")).toBeVisible({timeout: 15_000});
    await unlock(page);
    await expect(source).toHaveValue(COMMAND);

    await page.keyboard.press(process.platform === "darwin" ? "Control+Meta+l" : "Control+Alt+l");
    await expect(page.getByTestId("lock-question")).toContainText("the block you're editing");
    await page.getByTestId("lock-save").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
    expect(world.read(REPORT)).toContain(COMMAND);
});

test("books that are open elsewhere open with no password, and lock from here", async ({page}) => {
    world.openElsewhere();
    await page.goto(`${LOCKED_SERVER_URL}/app/#token=${API_TOKEN}`);
    await expect(page.getByTestId("lock-books")).toBeVisible();
    await expect(page.getByTestId("unlock-page")).toBeHidden();
    await page.getByTestId("lock-books").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
});
