// E2E for Reports > Custom against the REAL stack: the engine serving
// fixtures/custom-report/ on :5077 (playwright.config.ts webServer), whose
// `reports/` folder holds three reports made for this: "Spending" reads the
// open books, "Allotment club" reads others, and "Unfinished" names none.
//
// The engine keeps the choice for as long as it runs, for every browser, so
// this is one test, in order. It has no desktop: no Browse…, and "Get
// Reporter" where the app has "Open in Reporter". Both are covered in
// crates/ledgeline-server/tests/custom_report_endpoints.rs with a fake host.
//
// Read-only: LEDGELINE_UI_PREFS_IN_BROWSER keeps the choice in memory, and
// nothing here writes a journal or a report.

import {stat} from "node:fs/promises";
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5077";

test.beforeEach(async ({page}) => {
    await page.addInitScript(([url, token]) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token})), [
        API_URL,
        API_TOKEN,
    ] as const);
});

/** Open the chooser at its list of reports, wherever it opened. */
async function openReports(page: Page): Promise<void> {
    await page.getByTestId("custom-choose-report").or(page.getByTestId("custom-change")).click();
    const reports = page.getByTestId("custom-reports");
    const back = page.getByTestId("custom-back");
    await expect(reports.or(back)).toBeVisible();
    // It opens on the report on screen once that is found in the list.
    if (await page.getByTestId("custom-title").count()) await back.click();
    await expect(reports).toBeVisible();
}

async function show(page: Page, file: string, block: string): Promise<void> {
    await openReports(page);
    await page.getByTestId("custom-reports").getByText(file).click();
    await page.getByRole("radio", {name: block}).check();
    await page.getByTestId("custom-choose").click();
    await expect(page.getByTestId("custom-chooser")).toHaveCount(0);
    await expect(page.getByTestId("custom-title")).toHaveText(block);
}

test("custom: a block of a Reporter report, chosen, shown, filtered, exported and kept", async ({page}) => {
    await page.goto("/reports");
    await expect(page.getByRole("tab", {name: "Insights"})).toBeVisible();
    await page.keyboard.press("8");
    await expect(page.getByRole("tab").last()).toHaveText("Custom");
    await expect(page).toHaveURL(/[?&]tab=custom/);

    // Empty (or, on a retry, what the last attempt chose).
    const panel = page.getByTestId("custom-report");
    await expect(panel.getByTestId("custom-get-reporter")).toHaveAttribute("href", "https://zmre.github.io/ledgeline/reporter/");

    // By keyboard: the report, then the arrow keys through its blocks.
    await openReports(page);
    await expect(page.getByTestId("custom-reports").getByRole("button")).toHaveCount(3);
    await expect(page.getByTestId("custom-browse")).toHaveCount(0);
    await page.getByTestId("custom-reports").getByText("reports/spending.md").click();
    await expect(page.getByRole("radio", {name: "Spending by month"})).toBeFocused();
    await expect(page.getByTestId("custom-preview").locator("svg")).toBeVisible();
    await page.keyboard.press("ArrowDown");
    await expect(page.getByTestId("custom-preview").locator("svg title").first()).toHaveText("Top payees");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("custom-chooser")).toHaveCount(0);

    // The chart, with a value to read under the pointer.
    await expect(page.getByTestId("custom-from")).toContainText("From Spending · made in Ledgeline Reporter");
    await expect(page.getByTestId("report-block").locator("svg")).toContainText("Tallow & Rye");
    await page.getByTestId("report-block").locator("g.mark").first().hover();
    await expect(page.getByTestId("report-block-tip")).toContainText("$2,130.99");

    // The figures behind it: the table, and the chart once asked for.
    const exported = async (): Promise<number> => {
        const download = page.waitForEvent("download");
        await page.getByRole("button", {name: "Export report as xlsx"}).click();
        expect((await download).suggestedFilename()).toBe("top-payees.xlsx");
        return (await stat(await (await download).path())).size;
    };
    const include = page.getByRole("checkbox", {name: "Include the chart"});
    // Off at first; a retry finds what the last attempt left.
    await include.uncheck();
    const table = await exported();
    await include.focus();
    const saved = page.waitForResponse("**/api/custom-report/include-chart");
    await page.keyboard.press("Space");
    expect((await saved).ok()).toBe(true);
    await expect(include).toBeChecked();
    expect(await exported()).toBeGreaterThan(table);
    await page.reload();
    await expect(include).toBeChecked();

    // A filter leaves it alone and says so.
    await page.goto("/reports?tab=custom&q=groceries");
    await expect(page.getByTestId("custom-unfiltered")).toContainText("not just groceries");
    await expect(page.getByTestId("report-block").locator("svg")).toContainText("Tallow & Rye");
    await page.goto("/reports?tab=custom");
    await expect(page.getByTestId("report-block")).toBeVisible();
    await expect(page.getByTestId("custom-unfiltered")).toHaveCount(0);

    // A table, other books, a query only hledger answers, and no journal.
    await show(page, "reports/spending.md", "Last quarter");
    await expect(page.getByTestId("report-block").getByRole("row", {name: /^Total/})).toContainText("$464.16");
    // Excel has no chart for a table, so there is nothing to include.
    await expect(page.getByRole("button", {name: "Export report as xlsx"})).toBeVisible();
    await expect(include).toHaveCount(0);
    await show(page, "reports/allotment.md", "What the club spends on");
    await expect(page.getByTestId("custom-from")).toContainText("which reads club/club.journal");
    await show(page, "reports/spending.md", "Checking, day by day");
    await expect(page.getByTestId("custom-problem")).toContainText("Only hledger can work this one out");
    await expect(page.getByRole("button", {name: "Export report as xlsx"})).toHaveCount(0);
    await show(page, "reports/unfinished.md", "Which books?");
    await expect(page.getByTestId("custom-problem")).toContainText("This report has no journal yet.");

    // Nothing to scroll sideways on a phone.
    await show(page, "reports/spending.md", "Spending by month");
    await page.setViewportSize({width: 390, height: 844});
    await expect(page.getByTestId("report-block").locator("svg")).toHaveAttribute("width", /^3\d\d$/);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});
