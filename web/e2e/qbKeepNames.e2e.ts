// The QuickBooks import's naming modes and its Account List, in the real app
// against the default e2e engine (:5099, the sample journal).
//
// Read-only by design: the sample journal is shared by every e2e file, so
// this test stages, switches modes and uploads the Account List (all held in
// the engine's memory), and never presses Import. The writes are covered by
// crates/ledgeline-server/tests/qb_keep_names_endpoints.rs.

import {readFileSync} from "node:fs";
import {expect, test} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const QB_DIR = new URL("../../fixtures/import/qb-journal/", import.meta.url);
const XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

test.beforeEach(async ({page}) => {
    await page.addInitScript((token) => {
        localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: "http://127.0.0.1:5099", serverToken: token}));
    }, API_TOKEN);
});

test("switches a QuickBooks import to keeping its names and types each account from the Account List", async ({page}) => {
    await page.goto("/imports");
    await expect(page.getByTestId("imports-new")).toBeVisible();
    if ((await page.getByTestId("imports-drop-target").count()) === 0) test.skip(true, "this engine cannot stage imports");

    await page
        .locator('input[type="file"]')
        .first()
        .setInputFiles({name: "simple.xlsx", mimeType: XLSX, buffer: readFileSync(new URL("simple.xlsx", QB_DIR))});
    const panel = page.getByTestId("qb-journal-panel");
    await expect(panel).toBeVisible();

    // The sample journal has transactions and none of these names: rename is suggested.
    await expect(page.getByTestId("qb-mode-rename")).toBeChecked();
    await expect(page.getByTestId("qb-unmapped")).toBeVisible();

    // Keyboard: focus the selected radio and arrow to the other one.
    await page.getByTestId("qb-mode-rename").focus();
    await page.keyboard.press("ArrowUp");
    await expect(page.getByTestId("qb-mode-keep")).toBeChecked();
    const table = page.getByTestId("qb-keep");
    await expect(table).toBeVisible();
    await expect(page.getByTestId("qb-keep-row").filter({hasText: "3000 Member Equity"})).toContainText("account number");
    // The one account with neither a number nor a list entry is only a guess, and is marked as one.
    await expect(page.getByTestId("qb-keep-guessed")).toBeVisible();

    // The Account List: every type now comes from it.
    await page.getByTestId("qb-account-list-input").setInputFiles({
        name: "account-list.xlsx",
        mimeType: XLSX,
        buffer: readFileSync(new URL("account-list.xlsx", QB_DIR)),
    });
    await expect(page.getByTestId("qb-account-list-summary")).toContainText("49 accounts in account-list.xlsx");
    await expect(page.getByTestId("qb-account-list-summary")).toContainText("every export account is in it");
    const rows = page.getByTestId("qb-keep-row");
    await expect(rows.filter({hasText: "Riverbank BUSINESS CHECKING (0002)"}).getByTestId("qb-keep-type")).toHaveValue("C");
    await expect(rows.filter({hasText: "2005 Northbank Credit Card"})).toContainText("bsgroup: Credit cards");
    for (const row of await rows.all()) await expect(row).toContainText("Account List");
    await expect(page.getByTestId("qb-keep-guessed")).toHaveCount(0);
    await expect(page.getByTestId("qb-commit")).toBeEnabled();

    // Back to renaming: each account to map shows what a new account would be declared as.
    await page.getByTestId("qb-mode-rename").check();
    await expect(page.getByTestId("qb-unmapped")).toBeVisible();
    await expect(page.getByTestId("qb-unmapped-list-type").first()).toContainText("The Account List says:");
});
