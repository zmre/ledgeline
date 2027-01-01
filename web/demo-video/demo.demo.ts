// The demo video's shots, recorded in file order into target/demo-video/NN-*/.
// scripts/demo-video.sh joins them into docs/images/demo.{webp,mp4,webm,gif}.
//
//   01 a transaction typed into the plain-text journal and saved
//   02 …appears in Ledgeline by itself; then `/` search
//   03 keyboard only: balance sheet, P&L, cash flow, holdings
//   04 Categorize: skip, take a suggestion, apply one to its similar rows
//   05 the budget
//   06 end card
//
// Engines run over staged copies (docs-screenshots/stage.ts `demo` and
// `demoReview`), so the appended transaction and the saved review cards land
// under target/, never in fixtures/.
import {appendFileSync, readFileSync, rmSync} from "node:fs";
import {resolve} from "node:path";
import {expect, test as base, type Page} from "@playwright/test";
import {DEMO_ENGINES, DEMO_TOKEN, type DemoJournal} from "../playwright.demo.config";
import {finishMotion} from "../docs-screenshots/harness";
import {editorHtml, endCardHtml} from "./cards";
import {DEMO_MARKER} from "./marker";
import {caption, highlight, installKeyChips} from "./overlay";
import {record} from "./recorder";

const REPO = resolve(import.meta.dirname, "../..");
const OUT = resolve(REPO, "target/demo-video");
const DEMO_JOURNAL = resolve(REPO, "target/docs-screenshots/demo/sample.journal");

/** The sample journal's pinned today (web/e2e, docs shots). */
const SAMPLE_NOW = new Date(2026, 6, 8, 12, 0, 0);
/** The review fixture's TODAY. */
const REVIEW_NOW = new Date(2026, 9, 30, 12, 0, 0);

/** The end card's line under the name. */
const TAGLINE = "Local by design. Fast by nature. Free by choice.";

const NEW_ENTRY = [
    "2026-07-08 Whole Foods  ; cookout for Sam's birthday",
    "    expenses:food:groceries       $61.75",
    "    expenses:shopping             $22.45  ; cooler",
    "    liabilities:cc:visa",
];

type DemoOptions = {journal: DemoJournal; now: Date};

const test = base.extend<DemoOptions>({
    journal: ["demo", {option: true}],
    now: [SAMPLE_NOW, {option: true}],
    baseURL: async ({journal}, use) => use(`http://127.0.0.1:${DEMO_ENGINES[journal]}`),
    page: async ({page, journal, now}, use) => {
        await page.clock.setFixedTime(now);
        const seeded = {insightsOpen: false, serverUrl: `http://127.0.0.1:${DEMO_ENGINES[journal]}`, serverToken: DEMO_TOKEN};
        await page.addInitScript((value) => localStorage.setItem("ledgeline.settings.v1", value), JSON.stringify(seeded));
        await installKeyChips(page);
        await use(page);
    },
});

/** A pause the viewer can read in. */
const beat = (page: Page, ms: number) => page.waitForTimeout(ms);

const shotDir = (name: string) => resolve(OUT, name);

test.describe.configure({mode: "serial"});

// Every shot directory is rewritten below; drop the old ones, so a renamed or
// removed shot can't be joined into the video by scripts/demo-video.sh.
test.beforeAll(() => rmSync(OUT, {recursive: true, force: true}));

test("01 the plain-text journal", async ({page}) => {
    // The file as the sample ships it: the demo's own cleanup block (stage.ts) stays off screen.
    const whole = readFileSync(DEMO_JOURNAL, "utf8");
    const all = whole.slice(0, whole.indexOf(DEMO_MARKER)).trimEnd().split("\n");
    await page.setContent(editorHtml(all.slice(-8), all.length));
    await caption(page, "Your books are a plain-text hledger journal");
    const rec = await record(page, shotDir("01-edit"));
    await beat(page, 500);
    for (const line of ["", ...NEW_ENTRY]) {
        await page.evaluate((text) => (window as unknown as {typeLine: (t: string) => Promise<void>}).typeLine(text), line);
    }
    await beat(page, 300);
    await page.keyboard.press("Meta+s");
    await page.evaluate(() => (window as unknown as {saved: () => void}).saved());
    await beat(page, 700);
    await rec.stop();
});

test("02 it appears, then search", async ({page}) => {
    await page.goto("/");
    const rows = page.locator("tbody tr[data-txn]");
    await expect(rows.first()).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("02-app"));
    await caption(page, "Ledgeline sees the change and updates instantly");
    await beat(page, 500);
    appendFileSync(DEMO_JOURNAL, `\n${NEW_ENTRY.join("\n")}\n`);
    const added = rows.filter({hasText: "Whole Foods"});
    await expect(added).toBeVisible({timeout: 10_000});
    await added.scrollIntoViewIfNeeded();
    // A split is several table rows, its postings under its header, all in one slot.
    const slot = await added.getAttribute("data-slot");
    await highlight(page, `tbody tr[data-slot="${slot}"]`, 2600);
    await beat(page, 900);
    // The typed comments are there too.
    await added.getByRole("button", {name: "Show comments"}).hover();
    await beat(page, 1700);
    await page.mouse.move(0, 0);
    await beat(page, 200);

    await caption(page, "Everything is a keystroke away");
    await page.keyboard.press("/");
    await page.keyboard.type("groceries", {delay: 55});
    await beat(page, 1000);
    await page.keyboard.press("Escape");
    await beat(page, 300);

    await rec.stop();
});

test("03 reports and holdings", async ({page}) => {
    await page.goto("/");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("03-reports"));
    const tab = (name: string) => page.getByRole("tab", {name, exact: true});

    // Reports: the tabs are digits.
    await caption(page, "Reports: balance sheet, P&L, cash flow");
    await page.keyboard.press("g");
    await page.keyboard.press("r");
    await expect(page).toHaveURL(/\/reports/);
    await finishMotion(page);
    await beat(page, 900);
    for (const [key, name, hold] of [
        ["2", "Balance Sheet", 1500],
        ["3", "P&L", 1300],
        ["4", "Cash Flow", 1500],
    ] as const) {
        await page.keyboard.press(key);
        await expect(tab(name)).toHaveAttribute("aria-selected", "true");
        await finishMotion(page);
        await beat(page, 500);
        await page.keyboard.press("j");
        await beat(page, 180);
        await page.keyboard.press("j");
        await beat(page, hold - 680);
    }

    // Holdings: the chart flips between value and performance, then the table.
    await caption(page, "Holdings: value, gains and performance");
    await page.keyboard.press("g");
    await page.keyboard.press("h");
    await expect(page).toHaveURL(/\/holdings/);
    await expect(page.getByTestId("holdings-pie-panel")).toBeVisible();
    await finishMotion(page);
    await beat(page, 1300);
    // The chart is below the fold: bring it up before flipping it.
    await page.getByRole("button", {name: "Performance", exact: true}).evaluate((node) => node.scrollIntoView({block: "start", behavior: "smooth"}));
    await beat(page, 900);
    await page.keyboard.press("v");
    await finishMotion(page);
    await beat(page, 1800);
    await rec.stop();
});

test.describe("review", () => {
    test.use({journal: "demoReview", now: REVIEW_NOW});

    test("04 review unknowns", async ({page}) => {
        const position = page.getByTestId("review-position");
        const cardOf = (index: number) => page.locator(`[data-card-index="${index}"]`);
        await page.goto("/");
        await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
        await expect(page.getByTestId("review-unknowns-count")).toHaveText("8");
        await finishMotion(page);

        const rec = await record(page, shotDir("04-review"));
        await caption(page, "Review what the bank import couldn't categorize");
        await beat(page, 900);
        await page.keyboard.press("u");
        await expect(position).toHaveText("1 of 8");
        await beat(page, 600);
        // Skip the Venmo payment: no good guess for that one.
        await page.keyboard.press("n");
        await expect(position).toHaveText("2 of 8");
        await expect(cardOf(23).getByTestId("review-chip").first()).toHaveAttribute("aria-pressed", "true");
        await beat(page, 800);
        // Take the suggestion: categorize, mark reviewed, save, next.
        await page.keyboard.press("ControlOrMeta+Shift+Enter");
        await expect(position).toHaveText("3 of 8");
        await expect(cardOf(22)).toBeFocused();
        await beat(page, 600);
        // Blue Bottle: take the suggestion and its rename, then apply it to the similar rows.
        await page.keyboard.press("a");
        await beat(page, 250);
        await page.keyboard.press("Tab");
        await expect(cardOf(22).getByLabel("Account for posting 1")).toHaveValue("expenses:food:coffee");
        await beat(page, 400);
        await page.keyboard.press("Escape");
        await expect(cardOf(22)).toBeFocused();
        await page.keyboard.press("s");
        await expect(cardOf(22).getByTestId("review-similar")).toHaveAttribute("data-open", "");
        await expect(cardOf(22).getByTestId("review-similar-row").first().getByRole("checkbox")).toBeFocused();
        await beat(page, 350);
        await page.keyboard.press("Shift+A");
        await expect(cardOf(22).getByTestId("review-similar-all")).toBeChecked();
        await beat(page, 600);
        await caption(page, "…and apply it to every similar transaction");
        await page.keyboard.press("ControlOrMeta+Enter");
        await expect(position).toHaveText("4 of 5");
        await beat(page, 700);
        await page.keyboard.press("Escape");
        await expect(page.getByTestId("review-overlay")).toBeHidden();
        await expect(page.getByTestId("review-unknowns-count")).toHaveText("3");
        await finishMotion(page);
        await beat(page, 800);
        await rec.stop();
    });
});

test("05 budget", async ({page}) => {
    await page.goto("/");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await finishMotion(page);
    const rec = await record(page, shotDir("05-budget"));
    await caption(page, "Budgets, straight from your journal");
    await page.keyboard.press("g");
    await page.keyboard.press("b");
    await expect(page.getByTestId("budget-table-expense").getByText("expenses:food:groceries", {exact: true}).first()).toBeVisible();
    await finishMotion(page);
    await beat(page, 2300);
    await rec.stop();
});

test("06 end card", async ({page}) => {
    const icon = readFileSync(resolve(REPO, "web/static/ledgeline-icon.svg"), "utf8");
    await page.setContent(endCardHtml({icon, name: "Ledgeline", tagline: TAGLINE}));
    const rec = await record(page, shotDir("06-end"));
    await page.evaluate(() => document.body.classList.add("in"));
    await beat(page, 1900);
    await rec.stop();
});
