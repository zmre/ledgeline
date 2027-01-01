// Fixing a payee or a category in the journal's list, and taking it back,
// against the quick-edit engine on :5088: a scratch copy of
// fixtures/review-rules/ (see playwright.config.ts).
//
// What jsdom cannot show and this does: a real press, focus and click in that
// order, a double click whose first click puts a field under the pointer, the
// row keeping its height, and the BYTES each write and each undo left on disk.
//
// Every test puts the files back as it found them, with `z` where it can, so
// they can run in any order; they share one engine, so not at the same time.

import {readFileSync, writeFileSync} from "node:fs";
import {resolve} from "node:path";
import {expect, test, type Locator, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5088";
const FIXED_NOW = new Date(2026, 9, 30, 12, 0, 0); // local 2026-10-30, the fixture's today
const COPY = resolve(import.meta.dirname, "../../target/e2e-quick-edit");
const JOURNAL = resolve(COPY, "main.journal");
const RULES = resolve(COPY, "import/citi-2026.csv.rules");

test.describe.configure({mode: "serial"});

let before = "";
test.beforeEach(async ({page}) => {
    before = readFileSync(JOURNAL, "utf8");
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: false}));
        },
        [API_URL, API_TOKEN]
    );
    await page.goto("/?preset=all");
    // Editing waits on the write probe, like the toolbar button.
    await expect(page.getByRole("button", {name: "Add transaction"}).first()).toBeVisible();
    await expect(rowOf(page, "BLUE BOTTLE COFFEE 4412")).toBeVisible();
});

const rowOf = (page: Page, text: string): Locator => page.locator("tbody tr[data-txn]").filter({hasText: text});
/** The row whose fields are open: its description is in an input, so its text no longer finds it. */
const editing = (page: Page): Locator => page.locator("tr[data-quick-editing]");
const bar = (page: Page): Locator => page.getByTestId("change-bar");
const onDisk = (): string => readFileSync(JOURNAL, "utf8");

test("one click selects a row without moving it, and offers Edit details", async ({page}) => {
    const row = rowOf(page, "AMEX STORE");
    const height = (await row.boundingBox())?.height;
    await row.locator("td").first().click();
    await expect(row).toHaveAttribute("aria-current", "true");
    expect((await row.boundingBox())?.height).toBe(height);
    await row.getByRole("button", {name: "Edit details"}).click();
    await expect(page.getByRole("dialog", {name: "Edit transaction"})).toBeVisible();
});

test("a category is one click, a name and Enter, and z puts the file back byte for byte", async ({page}) => {
    const row = rowOf(page, "BLUE BOTTLE COFFEE 4412");
    const height = (await row.boundingBox())?.height;
    await row.getByRole("button", {name: "expenses:unknown"}).click();
    const category = editing(page).getByLabel("Edit category");
    await expect(category).toBeFocused();
    expect((await editing(page).boundingBox())?.height).toBe(height);
    await page.keyboard.type("expenses:auto:fuel");
    await page.keyboard.press("Escape"); // the list of accounts
    await page.keyboard.press("Enter");

    await expect(bar(page)).toContainText("Category changed to fuel");
    expect(onDisk()).toBe(before.replace(/(COFFEE 4412\n +)expenses:unknown /, "$1expenses:auto:fuel "));

    await page.keyboard.press("z");
    await expect(bar(page)).toContainText("Undone: Category changed to fuel");
    expect(onDisk()).toBe(before);
    await expect(row.getByRole("button", {name: "expenses:unknown"})).toBeVisible();
});

test("in one bank account's list only the other accounts show, and the one that shows is the one that changes", async ({page}) => {
    await page.goto("/?preset=all&acct=assets:bank:schwab");
    const [fee, interest] = [rowOf(page, "SCHWAB FEE"), rowOf(page, "SCHWAB INTEREST")];
    await expect(page.getByRole("columnheader", {name: "Other accounts"})).toBeVisible();
    await expect(fee).toContainText("→");
    await expect(fee.getByRole("button", {name: "expenses:unknown"})).toBeVisible();
    await expect(interest).toContainText("←");
    await expect(interest.getByRole("button", {name: "income:interest"})).toBeVisible();
    await expect(page.locator("tbody")).not.toContainText("schwab");

    // Its own posting comes first here, and the other is the one to change.
    await interest.locator("td").first().click();
    await page.keyboard.press("c");
    const category = editing(page).getByLabel("Edit category");
    await expect(category).toHaveValue("income:interest");
    await page.keyboard.type("income:bank");
    await page.keyboard.press("Escape"); // the list of accounts
    await page.keyboard.press("Enter");
    await expect(bar(page)).toContainText("Category changed to bank");
    expect(onDisk()).toBe(before.replace(/(SCHWAB INTEREST\n.*\n +)income:interest/, "$1income:bank"));
    await page.keyboard.press("z");
    await expect(bar(page)).toContainText("Undone");
    expect(onDisk()).toBe(before);

    // Every posting, when that is asked for.
    await page.keyboard.press("d");
    await expect(page.getByRole("columnheader", {name: "Accounts", exact: true})).toBeVisible();
    await expect(page.locator("tbody")).toContainText("schwab");
});

test("Tab goes from the description to the category, and a click away saves both as one change", async ({page}) => {
    await rowOf(page, "CORNER STORE").getByTestId("row-description").click();
    await expect(editing(page).getByLabel("Edit description")).toBeFocused();
    await page.keyboard.type("Corner Store");
    await page.keyboard.press("Tab");
    await expect(editing(page).getByLabel("Edit category")).toBeFocused();
    await page.keyboard.type("expenses:auto:fuel");
    // Another row, so the press lands on something that must not move first.
    await rowOf(page, "SCHWAB FEE").locator("td").first().click();

    await expect(bar(page)).toContainText("Renamed to Corner Store, category changed to fuel");
    await expect(rowOf(page, "SCHWAB FEE")).toHaveAttribute("aria-current", "true");
    expect(onDisk()).toContain("payee-key:corner store");
    await page.keyboard.press("z");
    await expect(bar(page)).toContainText("Undone");
    expect(onDisk()).toBe(before);
});

test("Escape leaves the entry alone, and so does a click away with nothing typed", async ({page}) => {
    await rowOf(page, "AMEX STORE").getByTestId("row-description").click();
    await page.keyboard.type("Something else");
    await page.keyboard.press("Escape");
    await expect(rowOf(page, "AMEX STORE")).toBeVisible();
    await rowOf(page, "AMEX STORE").getByTestId("row-description").click({delay: 20});
    await expect(editing(page)).toHaveCount(1);
    await page.getByRole("columnheader", {name: "Date"}).click();
    await expect(editing(page)).toHaveCount(0);
    await expect(bar(page)).toHaveCount(0);
    expect(onDisk()).toBe(before);
});

test("a double click opens the whole transaction, on a field too, and writes nothing", async ({page}) => {
    const dialog = page.getByRole("dialog", {name: "Edit transaction"});
    await rowOf(page, "VENMO FRIEND").locator("td").first().dblclick();
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await rowOf(page, "VENMO FRIEND").getByTestId("row-description").dblclick();
    await expect(dialog.getByLabel("Description", {exact: true})).toHaveValue("VENMO FRIEND");
    await expect(editing(page)).toHaveCount(0);
    expect(onDisk()).toBe(before);
});

test("after a change, the same for similar entries and a rule are one key each", async ({page}) => {
    const rules = readFileSync(RULES, "utf8");
    await rowOf(page, "BLUE BOTTLE COFFEE 4412").getByRole("button", {name: "expenses:unknown"}).click();
    await page.keyboard.type("expenses:auto:fuel");
    await page.keyboard.press("Escape");
    await page.keyboard.press("Enter");
    await expect(bar(page)).toContainText("Always do this for BLUE BOTTLE COFFEE");
    await expect(bar(page)).toContainText("Also change 1 like it");
    // The offers took no focus: the list still has the keys.
    await expect(page.locator("body")).toBeFocused();

    await page.keyboard.press("Shift+A");
    await expect(rowOf(page, "BLUE BOTTLE COFFEE 1001")).toContainText("expenses:auto:fuel");
    await page.keyboard.press("Shift+R");
    const dialog = page.getByRole("dialog", {name: "Always do this"});
    await expect(dialog.getByTestId("review-rule-count")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(dialog).toHaveCount(0);
    await expect(bar(page)).toContainText("Rule added to citi-2026.csv.rules");
    expect(readFileSync(RULES, "utf8")).toContain("account2 expenses:auto:fuel");

    // A rule is not a journal change, so undo passes it by.
    await page.keyboard.press("z");
    await expect(bar(page)).toContainText("Undone");
    await page.keyboard.press("z");
    await expect(rowOf(page, "BLUE BOTTLE COFFEE 4412")).toContainText("expenses:unknown");
    expect(onDisk()).toBe(before);
    writeFileSync(RULES, rules);
});

test("undo leaves a file that something else has changed since, and says so", async ({page}) => {
    await rowOf(page, "AMEX STORE").getByTestId("row-description").click();
    await page.keyboard.type("Amex Shop");
    await page.keyboard.press("Enter");
    await expect(bar(page)).toContainText("Renamed to Amex Shop");
    const outside = `${onDisk()}\n; written by an editor\n`;
    writeFileSync(JOURNAL, outside);
    await page.keyboard.press("z");
    await expect(bar(page)).toContainText("Not undone");
    expect(onDisk()).toBe(outside);
    writeFileSync(JOURNAL, before);
    // Until the engine has read it back, the next test's save would be refused.
    // The page asks every 5 seconds, as long as a plain wait lasts.
    await expect(rowOf(page, "AMEX STORE")).toBeVisible({timeout: 15_000});
});

test("a bank's id is nowhere in the list, is in the editor, and outlives the list's edits", async ({page}) => {
    // CHASE THING's whole comment is `id:FIT-0001`.
    const row = rowOf(page, "CHASE THING");
    await expect(row.getByRole("button", {name: "Show comments"})).toHaveCount(0);
    await page.keyboard.press("d");
    await expect(page.locator("tr[data-expanded]").first()).toBeVisible();
    await expect(page.locator("tbody")).not.toContainText("FIT-0001");
    await expect(row.getByTestId("header-facts")).toHaveCount(0);
    await page.keyboard.press("d");

    await row.getByTestId("row-description").click();
    await page.keyboard.type("Chase Thing");
    await page.keyboard.press("Enter");
    await expect(bar(page)).toContainText("Renamed to Chase Thing");
    expect(onDisk()).toMatch(/^2026-02-11 Chase Thing {2}; id:FIT-0001\b/m);

    await rowOf(page, "Chase Thing").locator("td").first().dblclick();
    const dialog = page.getByRole("dialog", {name: "Edit transaction"});
    await expect(dialog).toContainText("FIT-0001");
    await dialog.getByLabel("Date", {exact: true}).fill("2026-02-12");
    await dialog.getByRole("button", {name: /^Save/}).click();
    await expect(dialog).toHaveCount(0);
    expect(onDisk()).toMatch(/^2026-02-12 Chase Thing {2}; id:FIT-0001\b/m);

    // A card on a narrow screen opens the read-only sheet.
    await page.setViewportSize({width: 390, height: 844});
    await page.getByTestId("row-description").filter({hasText: "Chase Thing"}).click();
    const sheet = page.getByRole("dialog").filter({has: page.getByTestId("detail-postings")});
    await expect(sheet).toContainText("Chase Thing");
    await expect(sheet).not.toContainText("FIT-0001");
    writeFileSync(JOURNAL, before);
});
