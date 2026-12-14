// The journal's Export menu end to end, against the engine serving
// fixtures/sample.journal on :5099: both formats download, named for the
// date filter, and the hledger journal holds exactly the filtered
// transactions with its header.

import {readFile} from "node:fs/promises";
import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08, as smoke.e2e.ts

test.beforeEach(async ({page}) => {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: false}));
        },
        [API_URL, API_TOKEN]
    );
});

test("journal export: the hledger journal holds the filtered transactions", async ({page}) => {
    await page.goto("/?from=2026-04-01&to=2026-04-30");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await page.getByTestId("journal-export-menu").click();
    const [download] = await Promise.all([page.waitForEvent("download"), page.getByTestId("journal-export-hledger").click()]);
    expect(download.suggestedFilename()).toBe("journal-2026-04-01-to-2026-04-30.journal");
    const text = await readFile(await download.path(), "utf8");
    expect(text).toMatch(/^; Exported from Ledgeline/);
    expect(text).toContain(";   Dates: 2026-04-01 to 2026-04-30");
    // Every transaction header in the file is in April.
    const dates = [...text.matchAll(/^(\d{4}-\d{2}-\d{2})/gm)].map((match) => match[1]);
    expect(dates.length).toBeGreaterThan(0);
    for (const date of dates) expect(date >= "2026-04-01" && date <= "2026-04-30").toBe(true);
});

test("journal export: the Excel workbook still downloads from the menu", async ({page}) => {
    await page.goto("/?preset=all");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await page.getByTestId("journal-export-menu").click();
    const [download] = await Promise.all([page.waitForEvent("download"), page.getByTestId("journal-export-xlsx").click()]);
    expect(download.suggestedFilename()).toBe("journal-all-dates.xlsx");
});
