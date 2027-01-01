// A whole book of records moved in from Quicken: 150 spending categories over
// eleven years, with something of each kind the screen asks about.
//
// The engine (:5084) runs over a scratch copy that playwright.config.ts stages
// fresh. Only the last test writes to it, so the others see an empty journal
// whatever order a retry runs them in, up to that one.

import {mkdirSync, writeFileSync} from "node:fs";
import {fileURLToPath} from "node:url";
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";
import {CATEGORIES, quickenBook} from "./quickenBook";

const API = "http://127.0.0.1:5084";
const FILES = new URL("../../target/e2e-book-import/files/", import.meta.url);

/** `text` as a file on disk, by path: one that can be changed and read again. */
function onDisk(name: string, text: string): string {
    mkdirSync(FILES, {recursive: true});
    const path = fileURLToPath(new URL(name, FILES));
    writeFileSync(path, text);
    return path;
}

async function open(page: Page, path: string): Promise<void> {
    await page.goto("/imports");
    await expect(page.getByTestId("imports-drop-target")).toBeVisible();
    await page.locator('input[type="file"]').first().setInputFiles(path);
    await expect(page.getByTestId("qb-actions")).toBeVisible();
}

const row = (page: Page, name: string) => page.locator(`[data-testid="book-row"][data-name="${name}"]`);

test.beforeEach(async ({page}) => {
    await page.addInitScript(({serverUrl, token}) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl, serverToken: token})), {
        serverUrl: API,
        token: API_TOKEN,
    });
});

test("asks about a few names, and shows, finds and answers the other 150 without a wait", async ({page}) => {
    await open(page, onDisk("Family.qif", quickenBook()));

    // Checking has two records that can't be read, so it comes to something else.
    await expect(page.getByTestId("arrival-headline")).toContainText("1 account won't have the balance it has in the app the file is from");
    await expect(page.getByTestId("arrival-balance")).toContainText("1 of its records can't be read and is left out");
    await expect(page.getByTestId("arrival-balance")).toContainText("Lantern Books");
    await expect(page.getByTestId("book-accounts").getByTestId("book-row")).toHaveCount(3);
    await expect(page.getByTestId("qb-problems").getByTestId("qb-problem")).toHaveCount(2);
    await expect(page.getByTestId("book-sure").getByTestId("book-row")).toHaveCount(0);

    // Everything else, on demand, and one of it by name.
    await page.keyboard.press("v");
    expect(await page.getByTestId("book-sure").getByTestId("book-row").count()).toBeGreaterThanOrEqual(CATEGORIES.length);
    await page.keyboard.press("/");
    await expect(page.getByTestId("book-find")).toBeFocused();
    await page.keyboard.type("garden");
    await expect(row(page, "Garden:Seasonal")).toBeVisible();
    await expect(row(page, "Pets")).toHaveCount(0);
    await page.keyboard.press("Enter");
    await page.keyboard.press("e");
    await expect(page.getByTestId("book-examples")).toBeVisible();
    await page.keyboard.press("Escape");

    // A key held down must not fall behind: thirty moves well inside a second each.
    await page.keyboard.press("/");
    await page.keyboard.press("Control+a");
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Enter");
    const began = Date.now();
    for (let n = 0; n < 30; n += 1) await page.keyboard.press("j");
    expect(Date.now() - began).toBeLessThan(5_000);
});

test("reads the file again after it was corrected, and keeps the answers", async ({page}) => {
    const path = onDisk("Corrected.qif", quickenBook());
    await open(page, path);
    await expect(row(page, "Adjust")).toBeVisible();
    await row(page, "Adjust").getByTestId("book-accept").click();
    await expect(row(page, "Adjust")).toHaveAttribute("data-settled", "true");

    writeFileSync(path, quickenBook().replace("Dsomeday", "D11/20'25").replace("Tninety", "T-90.00"));
    await page.getByTestId("book-reread").click();
    // The browser may refuse a file that changed since it was picked. Then the page asks for it.
    const read = page.getByTestId("book-reread-note");
    await expect(read.or(page.getByTestId("book-reread-choose"))).toBeVisible();
    if (!(await read.isVisible())) await page.getByTestId("book-reread-input").setInputFiles(path);

    await expect(read).toContainText("2 transactions more than before");
    await expect(read).toContainText("Every record can be read.");
    await expect(page.getByTestId("qb-problem")).toHaveCount(0);
    await expect(row(page, "Adjust")).toHaveAttribute("data-settled", "true");
});

test("fits a phone: no sideways scrolling, and a button for every answer", async ({page}) => {
    await page.setViewportSize({width: 390, height: 844});
    await open(page, onDisk("Family.qif", quickenBook()));

    const check = row(page, "Adjust");
    await check.scrollIntoViewIfNeeded();
    for (const id of ["book-account", "book-kind", "book-accept", "book-examples-toggle"]) await expect(check.getByTestId(id)).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
    await expect(page.getByTestId("qb-commit")).toBeInViewport();
});

test("a file with nothing to ask is one press from imported", async ({page}) => {
    await open(page, onDisk("Plain.qif", quickenBook({records: 60, plain: true})));
    await expect(page.getByTestId("qb-problems")).toHaveCount(0);
    await expect(page.getByTestId("qb-unmapped")).toHaveCount(0);
    await expect(page.getByTestId("qb-commit")).toBeFocused();
});

// Last: the only one that writes.
test("moves eleven years in from the keyboard, and shows that everything arrived", async ({page}) => {
    await open(page, onDisk("Family.qif", quickenBook()));

    // The records that can't be read come first. One is given its date, the other is left out.
    const problems = page.getByTestId("qb-problem");
    await expect(problems.first()).toBeFocused();
    await page.keyboard.press("Enter");
    await page.keyboard.type("-90.00");
    await page.keyboard.press("Enter");
    await expect(problems.first()).toContainText("Amount -90.00");
    await page.keyboard.press("s");
    await expect(problems.nth(1)).toContainText("left out");

    // `y` takes everything else as it is shown, until Import has the focus.
    const commit = page.getByTestId("qb-commit");
    for (let n = 0; n < 40 && !(await commit.evaluate((button) => button === document.activeElement)); n += 1) await page.keyboard.press("y");
    await expect(commit).toBeFocused();
    await page.keyboard.press("ControlOrMeta+Enter");

    await expect(page.getByTestId("qb-imported")).toBeVisible({timeout: 30_000});
    await expect(page.getByTestId("arrival-headline")).toContainText("1 account doesn't have the balance it has in the app the file is from");
    await expect(page.getByTestId("arrival-balance")).toContainText("Lantern Books");
    await expect(page.getByTestId("book-balance")).toHaveCount(3);

    // Importing the same file again adds nothing.
    await open(page, onDisk("Family.qif", quickenBook()));
    await expect(page.getByTestId("qb-summary")).toContainText("there is nothing new to import");

    // What was reconciled there is reconciled here.
    await page.goto("/reconcile");
    await expect(page.getByTestId("reconcile-accounts")).toContainText("Reconciled through");

    // One more entry from those years corrects what the import worked out, so there is nothing to ask.
    await open(page, onDisk("Late.qif", "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD3/4'20\nT-9.75\nPJuniper Clinic\nLHealth\n^\n"));
    await page.getByTestId("qb-commit").click();
    await expect(page.getByTestId("qb-imported")).toBeVisible({timeout: 30_000});
    await expect(page.getByTestId("reconciled-guard")).toHaveCount(0);
});
