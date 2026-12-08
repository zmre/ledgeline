// Export (plan 57 §4.2): Excel downloads a workbook; PDF is saved, or says
// it needs the desktop app when the server has no webview.
import {expect, test} from "@playwright/test";
import {API_TOKEN, SERVER_URL} from "../playwright.config";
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

test("PDF export is offered only where the server can print, and reports what happened", async ({page, request}) => {
    const version = await request.get(`${SERVER_URL}/api/version`, {headers: {Authorization: `Bearer ${API_TOKEN}`}});
    const pdf = ((await version.json()) as {capabilities?: {pdf?: boolean}}).capabilities?.pdf === true;
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    await page.keyboard.press(`${MOD}+e`);
    await expect(page.getByTestId("export-menu")).toBeVisible();
    const button = page.locator('[data-action="export-pdf"]');
    if (!pdf) {
        await expect(button).toHaveCount(0);
        return;
    }
    await button.click();
    // `--server` has no save dialog: the server saves somewhere it chooses,
    // or answers why not; either way the app says what happened.
    await expect(page.getByTestId("notice")).toContainText(/Saved|desktop app|wasn't exported/);
});
