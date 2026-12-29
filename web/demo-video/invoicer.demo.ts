// Ledgeline Invoicer's demo video, recorded in file order into
// target/demo-video-invoicer/NN-*/. scripts/demo-video.sh joins the shots into
// docs/invoicer/images/demo.{webp,mp4,webm}.
//
//   01 Home: what is owed; then the invoice list
//   02 an invoice written from the keyboard, its table doing the arithmetic
//   03 sent, and shown as the customer gets it
//   04 the invoice's markdown file, then its entry in the journal
//   05 tracked time billed into a draft
//   06 end card
//
// The books are a staged copy of the sample (Juniper Studio), read as of its
// own reference date; everything written lands under target/.
import {readdirSync, readFileSync, rmSync} from "node:fs";
import {resolve} from "node:path";
import {expect, test as base, type Locator, type Page} from "@playwright/test";
import {finishMotion} from "../docs-screenshots/harness";
import {INVOICER_BOOKS, INVOICER_PORT, INVOICER_TOKEN} from "../playwright.demo-invoicer.config";
import {editorHtml, endCardHtml} from "./cards";
import {caption, installKeyChips} from "./overlay";
import {record} from "./recorder";

const REPO = resolve(import.meta.dirname, "../..");
const OUT = resolve(REPO, "target/demo-video-invoicer");
const BOOKS = resolve(REPO, "web", INVOICER_BOOKS);
/** The sample books' reference date (sample_books/README). */
const NOW = new Date(2026, 6, 3, 12, 0, 0);
/** The number the new invoice gets: the sample ends at 1008. */
const NUMBER = "1009";

const test = base.extend({
    page: async ({page}, use) => {
        await page.clock.setFixedTime(NOW);
        await installKeyChips(page);
        await use(page);
    },
});

const beat = (page: Page, ms: number) => page.waitForTimeout(ms);
const shotDir = (name: string) => resolve(OUT, name);

async function open(page: Page, path: string): Promise<void> {
    await page.goto(`http://127.0.0.1:${INVOICER_PORT}/app${path}#token=${INVOICER_TOKEN}`);
}

/** Press Tab until `target` has the focus. */
async function tabTo(page: Page, target: Locator, max = 20): Promise<void> {
    for (let step = 0; step < max; step += 1) {
        if (await target.evaluate((node) => node === document.activeElement || node.contains(document.activeElement))) return;
        await page.keyboard.press("Tab");
    }
    await expect(target).toBeFocused();
}

/** The invoice file numbered `number`, relative to the books. */
function invoiceFile(number: string): string {
    const name = readdirSync(resolve(BOOKS, "invoices")).find((f) => f.endsWith(` Invoice ${number}.md`));
    if (name === undefined) throw new Error(`no invoice ${number} in ${BOOKS}`);
    return `invoices/${name}`;
}

test.describe.configure({mode: "serial"});
test.beforeAll(() => rmSync(OUT, {recursive: true, force: true}));

test("01 what is owed", async ({page}) => {
    await open(page, "/");
    await expect(page.getByTestId("dashboard")).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("01-home"));
    await caption(page, "See what you're owed, and what's late");
    await beat(page, 2200);
    await page.keyboard.press("g");
    await page.keyboard.press("i");
    const rows = page.getByTestId("invoice-row");
    await expect(rows.first()).toBeVisible();
    await beat(page, 500);
    for (let i = 0; i < 4; i += 1) {
        await page.keyboard.press("j");
        await beat(page, 170);
    }
    await beat(page, 700);
    await rec.stop();
});

test("02 write an invoice", async ({page}) => {
    await open(page, "/invoices");
    await expect(page.getByTestId("invoice-row").first()).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("02-write"));
    await caption(page, "Write an invoice without touching the mouse");
    await beat(page, 400);
    await page.keyboard.press("n");
    const customer = page.getByTestId("new-customer");
    await expect(customer).toBeFocused();
    await beat(page, 300);
    await page.keyboard.type("Blueb", {delay: 70});
    await expect(page.getByRole("option", {name: /^Bluebird Bakery/})).toBeVisible();
    await beat(page, 350);
    await page.keyboard.press("Enter");
    await beat(page, 350);
    await tabTo(page, page.getByTestId("new-create"));
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`/app/invoices/${NUMBER}/edit$`));
    await expect(page.getByTestId("editor-heading")).toHaveText(`Invoice ${NUMBER}`);
    await beat(page, 400);

    // Before any row has the focus: the whole table stays in view while it fills.
    await page.getByTestId("grid-total").evaluate((node) => node.scrollIntoView({block: "center", behavior: "smooth"}));
    await beat(page, 600);
    const addItem = async (row: number, search: string, option: RegExp, quantity: string) => {
        await page.keyboard.press("Alt+Shift+I");
        await expect(page.getByLabel(`Row ${row} description`, {exact: true})).toBeFocused();
        await page.keyboard.type(search, {delay: 70});
        await expect(page.getByRole("option", {name: option})).toBeVisible();
        await beat(page, 300);
        await page.keyboard.press("Enter");
        await tabTo(page, page.getByLabel(`Row ${row} quantity`));
        await page.keyboard.press("ControlOrMeta+a");
        await page.keyboard.type(quantity, {delay: 70});
        await beat(page, 350);
    };
    await addItem(1, "Design", /^Design and development/, "12");
    await addItem(2, "Photo", /^Product photography/, "2");
    await caption(page, "The table does the arithmetic");
    await page.keyboard.press("Alt+Shift+D");
    await expect(page.getByTestId("grid-row")).toHaveCount(3);
    await expect(page.getByTestId("grid-total")).toHaveAttribute("data-optimistic", "false");
    await beat(page, 1100);
    await page.keyboard.press("ControlOrMeta+s");
    await expect(page.getByTestId("editor-saved")).toHaveText("Saved");
    await beat(page, 700);
    await rec.stop();
});

test("03 send it", async ({page}) => {
    await open(page, `/invoices/${NUMBER}/edit`);
    await expect(page.getByTestId("editor-heading")).toHaveText(`Invoice ${NUMBER}`);
    await expect(page.getByTestId("send-panel")).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("03-send"));
    await caption(page, "Send it, and it's in your books");
    await beat(page, 400);
    await page.keyboard.press("S");
    const confirm = page.getByTestId("confirm-send");
    await expect(confirm).toBeVisible();
    await beat(page, 800);
    await tabTo(page, page.getByTestId("confirm-send-confirm"));
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("editor-status")).toHaveText("Sent");
    await beat(page, 1100);
    await rec.stop();
});

test("04 the paper", async ({page}) => {
    await open(page, `/invoices/${NUMBER}`);
    await expect(page.getByTestId("invoice-paper")).toBeVisible();
    await finishMotion(page);
    await beat(page, 800); // the frame loads its page
    const rec = await record(page, shotDir("04-paper"));
    await caption(page, "This is what your customer gets, as a PDF");
    await beat(page, 900);
    await page.getByTestId("invoice-paper").evaluate((node) => node.scrollIntoView({block: "end", behavior: "smooth"}));
    await beat(page, 2000);
    await rec.stop();
});

test("05 plain text", async ({page}) => {
    const file = invoiceFile(NUMBER);
    const note = readFileSync(resolve(BOOKS, file), "utf8").trimEnd().split("\n");
    const table = note.findIndex((line) => line.startsWith("|"));
    await page.setContent(editorHtml(note.slice(table, table + 12), table + 12, `~/books/${file}`, "note"));
    const rec = await record(page, shotDir("05-files"));
    await caption(page, "The invoice is a markdown file…");
    await beat(page, 2200);
    const journal = readFileSync(resolve(BOOKS, "books.journal"), "utf8").split("\n");
    // Filed by date: the entry before it, the invoice's own three lines, and no more.
    const end = journal.findIndex((line) => line.includes(`invoice: ${NUMBER}`)) + 3;
    await page.setContent(editorHtml(journal.slice(end - 11, end), end, "~/books/books.journal"));
    await caption(page, "…and an ordinary entry in your hledger journal");
    await beat(page, 2500);
    await rec.stop();
});

test("06 bill tracked time", async ({page}) => {
    await open(page, "/");
    await expect(page.getByTestId("dashboard")).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("06-time"));
    await caption(page, "Bill the hours you tracked");
    await page.keyboard.press("g");
    await page.keyboard.press("u");
    await expect(page.getByTestId("unbilled-banner")).toBeVisible();
    await beat(page, 1200);
    await page
        .getByRole("button", {name: /^Bill Bluebird Bakery/})
        .first()
        .focus();
    await page.keyboard.press("Enter");
    const dialog = page.getByTestId("bill-dialog");
    await expect(dialog.getByTestId("bill-dialog-submit")).toBeEnabled();
    await beat(page, 2300);
    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(page.getByTestId("editor-heading")).toBeVisible();
    await page.getByTestId("grid-total").evaluate((node) => node.scrollIntoView({block: "center", behavior: "smooth"}));
    await beat(page, 1900);
    await rec.stop();
});

test("07 end card", async ({page}) => {
    const icon = readFileSync(resolve(REPO, "invoicer/web/static/ledgeline-invoicer-icon.svg"), "utf8");
    await page.setContent(endCardHtml({icon, name: "Ledgeline Invoicer", tagline: "Invoices and time, in plain text beside your books."}));
    const rec = await record(page, shotDir("07-end"));
    await page.evaluate(() => document.body.classList.add("in"));
    await beat(page, 1900);
    await rec.stop();
});
