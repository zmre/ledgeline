// Export (plan 57 §4.2): Excel downloads a workbook; PDF is saved, or says
// it needs the desktop app when the server has no webview.
import {expect, test} from "@playwright/test";
import {SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp} from "./helpers";

const MOD = process.platform === "darwin" ? "Meta" : "Control";

test("Excel export downloads a workbook named after the report", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    await page.keyboard.press(`${MOD}+e`);
    await expect(page.getByTestId("export-menu")).toBeVisible();
    const download = page.waitForEvent("download");
    await page.locator('[data-action="export-xlsx"]').click();
    expect((await download).suggestedFilename()).toBe("health.xlsx");
});

test("PDF export is saved, or explains it needs the desktop app", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    await page.keyboard.press(`${MOD}+e`);
    await page.locator('[data-action="export-pdf"]').click();
    // `--server` has no save dialog: the server answers 503 without a webview
    // (or a path it chose); either way the app says what happened.
    await expect(page.getByTestId("notice")).toContainText(/Saved|desktop app|wasn't exported/);
});
