// Export: Excel downloads a workbook; PDF is saved, or says
// it needs the desktop app when the server has no webview.
import {readFileSync} from "node:fs";
import {expect, test} from "@playwright/test";
import {appKind} from "../../../packages/ui/src/testing/appKind";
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

test("POST /api/export/pdf writes real PDFs where the server can print: one, another, then two at once", async ({request}, testInfo) => {
    test.setTimeout(90_000);
    const headers = {Authorization: `Bearer ${API_TOKEN}`};
    const version = (await (await request.get(`${SERVER_URL}/api/version`, {headers})).json()) as {capabilities?: {pdf?: boolean}};
    test.skip(version.capabilities?.pdf !== true, "this server can't print");
    const exported = async (name: string) => {
        const to = testInfo.outputPath(`${name}.pdf`);
        const response = await request.post(`${SERVER_URL}/api/export/pdf`, {headers, data: {path: "reports/health.md", to}});
        expect(response.status(), await response.text()).toBe(200);
        expect(readFileSync(to).subarray(0, 5).toString("latin1")).toBe("%PDF-");
    };
    await exported("first");
    await exported("second");
    await Promise.all([exported("third"), exported("fourth")]);
    expect(["BackgroundOnly", null], "it never comes to the front").toContain(appKind(SERVER_URL));
});
