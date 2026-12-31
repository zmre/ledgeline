// Reconciling an account against its statement, against the reconcile engine on
// :5087: a scratch copy of fixtures/reconcile/ (see playwright.config.ts).
//
// What jsdom cannot show and this does: the whole of it on a real keyboard, the
// BYTES a finished statement and its undo leave on disk, a draft that outlives
// the page, a journal changed under it, and a phone's width.
//
// Every test puts the folder back as it found it. They share one engine, so they
// run one at a time.

import {readFileSync, readdirSync, rmSync, writeFileSync} from "node:fs";
import {resolve} from "node:path";
import {expect, test, type Locator, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5087";
const FIXED_NOW = new Date(2026, 11, 5, 12, 0, 0); // local 2026-12-05: the November statement has come
const COPY = resolve(import.meta.dirname, "../../target/e2e-reconcile");
const JOURNAL = resolve(COPY, "books.journal");
const CHECKING = "/reconcile?account=assets:bank:checking";

test.describe.configure({mode: "serial"});

const onDisk = (): string => readFileSync(JOURNAL, "utf8");
const drafts = (): string[] => readdirSync(COPY).filter((name) => name.startsWith(".ledgeline-reconcile-"));

/** Which reading of the books the engine is serving. */
async function generation(page: Page): Promise<string> {
    const answer = await page.request.get(`${API_URL}/api/reconcile/accounts`, {headers: {Authorization: `Bearer ${API_TOKEN}`}});
    return ((await answer.json()) as {generation: string}).generation;
}

/** Change the journal behind the engine's back, and wait until it has noticed: it lets a save settle first. */
async function rewrite(page: Page, text: string): Promise<void> {
    const was = await generation(page);
    writeFileSync(JOURNAL, text);
    await expect.poll(() => generation(page)).not.toBe(was);
}

let before = "";
test.beforeEach(async ({page}) => {
    before = onDisk();
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, insightsOpen: false}));
        },
        [API_URL, API_TOKEN]
    );
});
test.afterEach(async ({page}) => {
    // A page left with ticks not yet kept sends them on its way out, which would
    // put back the draft removed here.
    const kept = page.getByTestId("reconcile-kept");
    if ((await kept.count()) > 0) await expect(kept).toHaveText("Your ticks are kept on this device.");
    await page.goto("about:blank");
    if (onDisk() !== before) await rewrite(page, before);
    for (const name of drafts()) rmSync(resolve(COPY, name), {force: true});
});

const row = (page: Page, text: string): Locator => page.locator("[data-row]").filter({hasText: text});
const standing = (page: Page): Locator => page.getByTestId("reconcile-standing");
const finish = (page: Page): Locator => page.getByTestId("reconcile-finish");

/** Through the statement form, to the entries. */
async function begin(page: Page, balance: string): Promise<void> {
    await page.goto(CHECKING);
    await expect(page.getByTestId("statement-date")).toHaveValue("2026-11-30");
    await expect(page.getByTestId("statement-balance")).toBeFocused();
    await page.keyboard.type(balance);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("reconcile-bar")).toBeVisible();
    await expect(row(page, "#1006")).toHaveAttribute("aria-current", "true");
}

test("a statement, start to finish, without the mouse, and z puts the file back byte for byte", async ({page}) => {
    await page.goto("/?preset=all");
    await expect(page.getByTestId("reconcile-link").first()).toBeVisible();
    await page.keyboard.press("g");
    await page.keyboard.press("c");
    await expect(page.getByTestId("reconcile-accounts")).toContainText("Reconciled through Oct 31");
    await page.keyboard.press("j");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("statement-balance")).toBeFocused();
    await page.keyboard.type("2000");
    await page.keyboard.press("Enter");

    // The October check, the bus and the card payment; not check 1007; the fee.
    await expect(row(page, "#1006")).toHaveAttribute("aria-current", "true");
    for (const key of ["Space", "Space", "Space", "j", "Space"]) await page.keyboard.press(key);
    await expect(standing(page)).toContainText("Everything matches: 4 entries add up to your statement.");
    await expect(standing(page)).toContainText("1 entry hasn't reached the bank yet.");
    expect(onDisk()).toBe(before); // nothing is written before Finish

    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(page.getByTestId("reconcile-finished")).toContainText("Checking is reconciled through November 30.");
    expect(onDisk()).toContain(
        "2026-11-30 * Statement balance  ; assert:, reconciled:2026-11-30, statement:2000.00\n    assets:bank:checking  $0.00  = $850.00"
    );
    expect(onDisk()).toContain("$-1,150.00  ; reconciled:2026-11-30"); // the October check arrived
    expect(onDisk()).toContain("2026-11-28 (1007) Check to landlord"); // and this one hasn't
    expect(drafts()).toEqual([]);

    await page.keyboard.press("z");
    await expect(page.getByTestId("change-bar")).toContainText("Undone: Reconciled checking");
    expect(onDisk()).toBe(before);
});

test("what is off is named, and one key puts it right", async ({page}) => {
    await begin(page, "2000");
    for (const key of ["Space", "Space", "Space"]) await page.keyboard.press(key);
    await expect(finish(page)).toBeDisabled();
    await page.keyboard.press("f");
    await expect(page.getByTestId("reconcile-ideas")).toContainText("Is “Bank fee” on November 30, for $-5.00, on your statement?");
    await page.keyboard.press("1");
    await expect(finish(page)).toBeEnabled();
    await expect(row(page, "Bank fee").getByRole("checkbox")).toBeChecked();
});

test("a difference is written off from the keyboard, and each undo takes one step back", async ({page}) => {
    // What is on the statement comes to $2,000.00.
    await begin(page, "1987.66");
    for (const key of ["Space", "Space", "Space", "j", "Space"]) await page.keyboard.press(key);
    await expect(standing(page)).toContainText("Still off by $12.34.");
    await page.keyboard.press("a");
    const form = page.getByTestId("reconcile-adjust");
    await expect(form).toContainText("your books show $12.34 more than the statement.");
    await expect(form.getByRole("combobox")).toHaveValue("equity:balance adjustments");
    await expect(page.getByTestId("reconcile-adjust-write")).toBeFocused();
    await page.keyboard.press("Enter");

    await expect(finish(page)).toBeFocused();
    await expect(page.getByTestId("reconcile-difference")).toHaveText("$0.00");
    await expect(row(page, "Balance adjustment").getByRole("checkbox")).toBeChecked();
    const adjusted = onDisk();
    expect(adjusted).toContain("2026-11-30 * Balance adjustment\n    assets:bank:checking        $-12.34\n    equity:balance adjustments  $12.34\n");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("reconcile-finished")).toContainText("Checking is reconciled through November 30.");
    expect(onDisk()).toContain("statement:1987.66\n    assets:bank:checking  $0.00  = $837.66");

    await page.keyboard.press("z");
    await expect(page.getByTestId("change-bar")).toContainText("Undone: Reconciled checking");
    expect(onDisk()).toBe(adjusted);
    await expect(finish(page)).toBeEnabled();
    await page.keyboard.press("z");
    await expect(page.getByTestId("change-bar")).toContainText("Undone: Added Balance adjustment");
    expect(onDisk()).toBe(before);
    await expect(standing(page)).toContainText("Still off by $12.34.");
});

test("on a card the difference is said as what you owe, and can go to an expense", async ({page}) => {
    await page.setViewportSize({width: 390, height: 844});
    await page.goto("/reconcile?account=liabilities:cards:visa");
    await expect(page.getByTestId("statement-balance")).toBeFocused();
    // The books have $138.60 owed.
    await page.keyboard.type("150.94");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("reconcile-bar")).toBeVisible();
    for (const box of await page.locator("[data-row]").getByRole("checkbox").all()) await box.check();
    await expect(standing(page)).toContainText("Still off by $12.34.");

    await page.getByTestId("reconcile-adjust-open").click();
    const form = page.getByTestId("reconcile-adjust");
    await expect(form).toContainText("your books show you owing $12.34 less than the statement.");
    await expect(page.getByTestId("reconcile-adjust-write")).toBeInViewport();
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
    await page.keyboard.press("Shift+Tab");
    await expect(form.getByRole("combobox")).toBeFocused();
    await page.keyboard.type("expenses:unknown");
    await page.keyboard.press("Enter");

    await expect(finish(page)).toBeFocused();
    expect(onDisk()).toContain("2026-11-30 * Balance adjustment\n    liabilities:cards:visa  $-12.34\n    expenses:unknown        $12.34\n");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("reconcile-finished")).toContainText("Visa is reconciled through November 30.");
    expect(onDisk()).toContain("statement:-150.94\n    liabilities:cards:visa  $0.00  = $-150.94");
    await page.keyboard.press("z");
    await expect(page.getByTestId("change-bar")).toContainText("Undone: Reconciled visa");
    await page.keyboard.press("z");
    await expect(page.getByTestId("change-bar")).toContainText("Undone: Added Balance adjustment");
    expect(onDisk()).toBe(before);
});

test("ticks outlast a reload and a journal changed on disk, and a lost one is named", async ({page}) => {
    await begin(page, "2000");
    for (const key of ["Space", "Space", "Space"]) await page.keyboard.press(key);
    await expect(page.getByTestId("reconcile-kept")).toHaveText("Your ticks are kept on this device.");
    expect(drafts()).toHaveLength(1);

    await page.goto(CHECKING);
    await expect(page.getByTestId("reconcile-bar")).toBeVisible();
    await expect(row(page, "City Transit").getByRole("checkbox")).toBeChecked();

    // Someone changes the bus fare in a text editor.
    await rewrite(page, before.replace("$45.00", "$46.00"));
    await page.goto(CHECKING);
    await expect(page.getByText("An entry you had ticked changed or went away since.")).toBeVisible();
    await expect(row(page, "City Transit").getByRole("checkbox")).not.toBeChecked();
    await expect(row(page, "Card payment").getByRole("checkbox")).toBeChecked();
});

test("a reconciled entry's payee changes without a question, and deleting it asks first", async ({page}) => {
    await page.goto("/?preset=all");
    await expect(page.getByRole("button", {name: "Add transaction"}).first()).toBeVisible();
    const paycheck = page.locator("tbody tr[data-txn]").filter({hasText: "Paycheck"});
    await expect(paycheck.getByRole("button", {name: /currently reconciled/})).toBeVisible();

    await paycheck.getByTestId("row-description").click();
    await page.keyboard.type("Wages");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("change-bar")).toContainText("Wages");
    await expect(page.getByTestId("reconciled-guard")).toHaveCount(0);
    await page.keyboard.press("z");
    await expect.poll(onDisk).toBe(before);

    await paycheck.locator("td").first().click();
    await page.keyboard.press("x");
    await page.keyboard.press("x");
    await expect(page.getByRole("dialog", {name: "October is already reconciled"})).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("reconciled-guard")).toHaveCount(0);
    expect(onDisk()).toBe(before);
});

test("on a phone nothing runs off the side, and the difference and Finish stay in sight", async ({page}) => {
    await page.setViewportSize({width: 390, height: 844});
    await begin(page, "2000");
    await page.mouse.wheel(0, 2000);
    await expect(finish(page)).toBeInViewport();
    await expect(page.getByTestId("reconcile-difference")).toBeInViewport();
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
});
