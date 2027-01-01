// Books in a protected file, end to end against :5085, whose world is made up
// (target/e2e-locked/, scripts/stage-locked-books.sh, staged fresh per run):
// unlock, a wrong password, Lock Books with something unsaved and with another
// program in the way, a drive that goes away under typed text, and a file that is
// open elsewhere or in use. Last, new books in a file of their own.
//
// CI's Nix binary has no fakes, so the config starts no such server and the
// spec skips there ($LEDGELINE_BIN is set).

import {existsSync, readFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {MadeUpWorld, PASSWORD} from "../../packages/ui/src/lockedBooks/madeUpWorld";
import {API_TOKEN} from "../playwright.config";

const world = new MadeUpWorld("../target/e2e-locked");

test.skip(process.env.LEDGELINE_BIN !== undefined, "CI's release binary has no made-up protected files (needs --features test-fakes)");
test.describe.configure({mode: "serial"});

test.beforeEach(async ({page}) => {
    await page.addInitScript(
        ([url, token]) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token})),
        ["http://127.0.0.1:5085", API_TOKEN]
    );
});

async function unlock(page: Page): Promise<void> {
    await expect(page.getByTestId("unlock-password")).toBeFocused();
    await page.keyboard.type(PASSWORD);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-page")).toBeHidden();
}

/** The books, open: unlocked first when the test before left them locked. */
async function openBooks(page: Page): Promise<void> {
    await page.goto("/");
    await expect(page.getByTestId("unlock-password").or(page.getByTestId("lock-books"))).toBeVisible();
    if (await page.getByTestId("unlock-password").isVisible()) await unlock(page);
    await expect(page.getByTestId("lock-books")).toBeVisible();
}

test("any page asks for the password first, and the right one opens the books", async ({page}) => {
    await page.goto("/reports");
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    await expect(page.getByTestId("unlock-password")).toBeFocused();

    await page.keyboard.type("wrong");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-problem")).toHaveText("That password didn't work. Check Caps Lock.");
    // Selected, so typing replaces it.
    await unlock(page);
    await expect(page.getByTestId("lock-books")).toBeVisible();
    expect(world.isLocked).toBe(false);
});

test("a drive that goes away leaves what was typed", async ({page}) => {
    await openBooks(page);
    await page.getByRole("button", {name: "Add transaction"}).click();
    const description = page.getByRole("combobox", {name: "Description", exact: true});
    await description.fill("Corner Bakery");
    world.pullOut();
    await expect(page.getByTestId("unlock-gone")).toBeVisible({timeout: 15_000});
    await unlock(page);
    await expect(description).toHaveValue("Corner Bakery");
});

test("Lock Books asks about what isn't saved, and says what has the books open", async ({page}) => {
    await openBooks(page);
    await page.getByRole("button", {name: "Add transaction"}).click();
    const description = page.getByRole("combobox", {name: "Description", exact: true});
    await description.fill("Corner Bakery");
    await page.keyboard.press(process.platform === "darwin" ? "Control+Meta+l" : "Control+Alt+l");
    const question = page.getByTestId("lock-question");
    await expect(question).toContainText("the transaction");
    await expect(page.getByTestId("lock-stay")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question).toBeHidden();
    await expect(description).toHaveValue("Corner Bakery");

    world.say("busy = Microsoft Excel|march.xlsx");
    await page.keyboard.press(process.platform === "darwin" ? "Control+Meta+l" : "Control+Alt+l");
    await page.getByTestId("lock-lose").click();
    await expect(question).toContainText("Microsoft Excel still has march.xlsx open.");
    expect(world.isLocked).toBe(false);

    world.say();
    await page.getByTestId("lock-again").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    await expect(page).toHaveURL(/\/unlock$/);
    expect(world.isLocked).toBe(true);
});

test("a file that is nearly full says so once", async ({page}) => {
    world.say("left = 8000000");
    await openBooks(page);
    await expect(page.getByTestId("locked-books-note")).toContainText("8 MB left");
    await page.getByTestId("locked-books-note").getByRole("button", {name: "Dismiss"}).click();
    await page.reload();
    await expect(page.getByTestId("lock-books")).toBeVisible();
    await expect(page.getByTestId("locked-books-note")).toBeHidden();
    world.say();
});

/** The books, locked, and the page asking for their password. */
async function lockBooks(page: Page): Promise<void> {
    await openBooks(page);
    await page.getByTestId("lock-books").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
}

test("books that are open elsewhere open with no password, and lock from here", async ({page}) => {
    await lockBooks(page);
    world.openElsewhere();
    await page.goto("/journal");
    await expect(page.getByTestId("lock-books")).toBeVisible();
    await expect(page.getByTestId("unlock-page")).toBeHidden();
    await page.getByTestId("lock-books").click();
    await expect(page.getByRole("heading", {name: "Our Books is locked"})).toBeVisible();
    expect(world.isLocked).toBe(true);
});

test("a file another program is using says so, and keeps the password for another try", async ({page}) => {
    await lockBooks(page);
    world.say("in-use = yes");
    await page.getByTestId("unlock-password").fill(PASSWORD);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-problem")).toHaveText("Another program is still using this file. Wait a moment, then try again.");
    await expect(page.getByTestId("unlock-password")).toHaveValue(PASSWORD);
    world.say();
    await page.getByTestId("unlock-submit").click();
    await expect(page.getByTestId("lock-books")).toBeVisible();
});

const QIF = "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD3/21/2026\nT-9.80\nPCorner Bakery\nLFood\n^\n";

test("a new ledger goes into the file of the books that are locked, and stays on its page", async ({page}, {retry}) => {
    await lockBooks(page);
    world.pick();
    await page.goto("/new");
    await page.getByTestId("new-ledger-path-import").click();
    await page.getByTestId("new-ledger-next").click();
    await page.getByTestId("new-ledger-source").selectOption("banktivity");
    await page.getByTestId("new-ledger-source-file").setInputFiles({name: "home.qif", mimeType: "application/qif", buffer: Buffer.from(QIF)});
    await page.getByTestId("new-ledger-next").click();
    await page.getByTestId("new-ledger-next").click();
    await page.getByTestId("new-ledger-pick-folder").click();
    await unlock(page);
    const inside = page.getByTestId("new-ledger-inside");
    await inside.fill(`Next ${retry}`);

    // Back from another program: the page asks again whether the books are locked.
    for (let looks = 0; looks < 2; looks += 1) {
        const looked = page.waitForResponse((response) => new URL(response.url()).pathname === "/api/locked-books");
        await page.evaluate(() => window.dispatchEvent(new Event("focus")));
        await looked;
    }
    await page.waitForTimeout(500);
    await expect(inside).toHaveValue(`Next ${retry}`);
    await expect(page).toHaveURL(/\/new$/);

    await page.getByTestId("new-ledger-create").click();
    await expect(page).toHaveURL(/\/imports/);
    await expect(page.getByText("home.qif").first()).toBeVisible();
    await expect(page.getByTestId("lock-books")).toBeVisible();
});

// Last: these books stay open in place of the others.
test("a new ledger goes into a locked file, with an import under way", async ({page}, {retry}) => {
    const name = `New Books ${retry}`;
    const made = join(world.unlockedAs(name), "main.journal");
    world.pickNew(name);
    await openBooks(page);
    await page.goto("/new");
    await page.getByTestId("new-ledger-path-import").click();
    await page.getByTestId("new-ledger-next").click();
    await page.getByTestId("new-ledger-source").selectOption("banktivity");
    await page.getByTestId("new-ledger-source-file").setInputFiles({name: "home.qif", mimeType: "application/qif", buffer: Buffer.from(QIF)});
    await page.getByTestId("new-ledger-next").click();
    await page.getByTestId("new-ledger-currency").selectOption("eur");
    await page.getByTestId("new-ledger-next").click();

    // Left at the question: the file stays locked, and the wizard where it was.
    const pick = page.getByTestId("new-ledger-pick-folder");
    await pick.press("Enter");
    await expect(page.getByRole("heading", {name: `${name} is locked`})).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("button", {name: "Back to the new ledger"})).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-page")).toBeHidden();
    await expect(pick).toBeFocused();

    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-password")).toBeFocused();
    await page.keyboard.type("wrong");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("unlock-problem")).toHaveText("That password didn't work. Check Caps Lock.");
    await unlock(page);
    await expect(page.getByTestId("new-ledger-folder")).toContainText(name);
    await expect(page.getByTestId("new-ledger-inside")).toBeFocused();
    await expect(page.getByTestId("new-ledger-title")).toHaveValue(name);
    expect(existsSync(made)).toBe(false);

    await page.getByTestId("new-ledger-create").click();
    await expect(page).toHaveURL(/\/imports/);
    await expect(page.getByText("home.qif").first()).toBeVisible();
    await expect(page.getByTestId("lock-books")).toBeVisible();
    expect(readFileSync(made, "utf8")).toContain("€");

    await page.getByTestId("lock-books").click();
    await expect(page.getByTestId("lock-question").or(page.getByRole("heading", {name: `${name} is locked`}))).toBeVisible();
    if (await page.getByTestId("lock-question").isVisible()) await page.getByTestId("lock-lose").click();
    await expect(page.getByRole("heading", {name: `${name} is locked`})).toBeVisible();
    expect(existsSync(made)).toBe(false);
});
