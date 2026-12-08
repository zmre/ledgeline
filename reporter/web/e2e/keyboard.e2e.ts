// Keyboard-only flows (plan 57 §7.1): the chooser, blocks, expand, copy,
// views, help and the palette, with no mouse.
import {expect, test} from "@playwright/test";
import {SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

test("chooser → report → block → expand → copy, all by keys", async ({page}) => {
    await openApp(page, SERVER_URL);
    await page.keyboard.press("/");
    const chooser = page.getByTestId("chooser");
    await expect(chooser).toBeVisible();
    await expect(page.getByTestId("chooser-chip")).toHaveText("type:report");
    await page.keyboard.type("Money");
    await expect(page.getByTestId("chooser-results").getByRole("option").first()).toContainText("Money");
    await page.keyboard.press("Enter");
    await expect(chooser).toBeHidden();
    await expect(page.getByTestId("report-title")).toContainText("Money");
    await blocksRendered(page);

    // Keys typed while the frame has focus reach the app too.
    await reportFrame(page).locator("body").click();
    await page.keyboard.press("j");
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveCount(1);
    await page.keyboard.press("f");
    const sheet = page.getByTestId("expand-sheet");
    await expect(sheet).toBeVisible();
    await expect(page.getByTestId("expand-command")).toContainText("hledger");
    await page.keyboard.press("y");
    await expect(page.getByTestId("notice")).toContainText("Copied");
    expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("hledger");
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
});

test("the chooser's chip comes off with Backspace in an empty query", async ({page}) => {
    await openApp(page, SERVER_URL);
    await page.keyboard.press(process.platform === "darwin" ? "Meta+k" : "Control+k");
    await expect(page.getByTestId("chooser-chip")).toBeVisible();
    await page.keyboard.press("Backspace");
    await expect(page.getByTestId("chooser-chip")).toBeHidden();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("chooser")).toBeHidden();
});

test("v cycles the view and the page re-renders in it", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    const pressed = page.locator('[data-action^="view-"][aria-pressed="true"]');
    // health.md has a grid-template: dashboard by default.
    await expect(pressed).toHaveAttribute("data-action", "view-dashboard");
    // dashboard → document → slides → dashboard.
    await page.keyboard.press("v");
    await expect(pressed).toHaveAttribute("data-action", "view-document");
    await blocksRendered(page);
    await expect(reportFrame(page).locator(".mbr-grid")).toHaveCount(0);
    await page.keyboard.press("v");
    await expect(pressed).toHaveAttribute("data-action", "view-slides");
    // Back to the report's own view.
    await page.keyboard.press("v");
    await expect(pressed).toHaveAttribute("data-action", "view-dashboard");
});

test("? lists the actions and the palette runs one", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    // The sheet lists the keys that work now: the Block keys need a block.
    await page.keyboard.press("j");
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveCount(1);
    await page.keyboard.press("?");
    const help = page.getByTestId("key-help");
    await expect(help).toBeVisible();
    for (const label of ["Find a report", "Next block", "Expand the block", "Copy the hledger command", "Export…"]) {
        await expect(help).toContainText(label);
    }
    await page.keyboard.press("Escape");
    await expect(help).toBeHidden();
    await page.keyboard.press(process.platform === "darwin" ? "Meta+Shift+P" : "Control+Shift+P");
    const palette = page.getByTestId("palette");
    await expect(palette).toBeVisible();
    await expect(palette.getByRole("textbox")).toBeFocused();
    // MERGE SEAM (A): Settings is a page (plan 58 U2).
    await page.keyboard.type("settings");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("settings")).toBeVisible();
});

test("H and L walk the folder's reports", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await page.keyboard.press("L");
    await expect(page.getByTestId("report-title")).toContainText("Money");
    await page.keyboard.press("H");
    await expect(page.getByTestId("report-title")).toHaveText("Health");
});
