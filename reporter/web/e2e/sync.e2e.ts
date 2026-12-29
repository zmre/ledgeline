// Sync in Reporter, over the server on 5186 and its scratch copy of the
// `sync` fixture: a watched folder of invented statements, set up in
// `ledgeline.toml` as Ledgeline would. Sync now (⌘⇧S, the top bar's button)
// imports them into the journal, the toast says so, the status follows, and
// the open report shows the new total without a reload. Settings has the one
// toggle, "Keep dashboards updated" (browser-kept settings here, so nothing
// is written to a settings file and no background sync runs).
import {existsSync, readdirSync, readFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test} from "@playwright/test";
import {SYNC_COPY, SYNC_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

test.describe.configure({mode: "serial"});

const books = (file: string): string => join(import.meta.dirname, "..", SYNC_COPY, file);

test("Sync now imports the watched statements and the report shows them", async ({page}) => {
    await openApp(page, SYNC_SERVER_URL, "reports/groceries.md");
    await blocksRendered(page);
    const bar = page.getByTestId("top-bar");
    await expect(bar.getByTestId("sync-status")).toHaveText("Not synced yet");
    await expect(bar.locator('[data-action="sync-now"]')).toBeEnabled();
    await expect(reportFrame(page).locator(".lr-block").first()).not.toContainText("30.00");

    await page.keyboard.press("ControlOrMeta+Shift+KeyS");
    await expect(page.getByTestId("notice")).toContainText("Imported 2");
    await expect(bar.getByTestId("sync-status")).toHaveText(/Synced just now/);

    const journal = readFileSync(books("main.journal"), "utf8");
    expect(journal).toContain("Corner market");
    expect(journal).toContain("Green grocer");
    // This device's sync state is in its own file; the statement stays put.
    expect(readdirSync(books(".")).some((name) => name.startsWith(".ledgeline-sync-"))).toBe(true);
    expect(existsSync(books("inbox/august.csv"))).toBe(true);
    // The dashboard hears the write and re-renders its block.
    await expect(reportFrame(page).locator(".lr-block").first()).toContainText("30.00");
});

test("a second Sync now finds nothing new", async ({page}) => {
    await openApp(page, SYNC_SERVER_URL);
    await page.getByTestId("top-bar").locator('[data-action="sync-now"]').click();
    await expect(page.getByTestId("notice")).toContainText("Nothing new");
    const journal = readFileSync(books("main.journal"), "utf8");
    expect(journal.split("Corner market").length - 1).toBe(1);
});

test("Settings has the one toggle, Keep dashboards updated", async ({page}) => {
    await openApp(page, SYNC_SERVER_URL);
    await page.keyboard.press("ControlOrMeta+Comma");
    const toggle = page.getByTestId("keep-updated");
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
    // Checked at once, and still checked when the save has answered.
    const saved = page.waitForResponse((r) => r.url().endsWith("/api/ui-prefs") && r.request().method() === "PATCH");
    await toggle.check();
    expect((await (await saved).json()).prefs.autoSync).toBe(true);
    await expect(toggle).toBeChecked();
    await expect(page.getByTestId("keep-updated-none")).toHaveCount(0);
});
