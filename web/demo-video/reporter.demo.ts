// Ledgeline Reporter's demo video, recorded in file order into
// target/demo-video-reporter/NN-*/. scripts/demo-video.sh joins the shots into
// docs/reporter/images/demo.{webp,mp4,webm}.
//
//   01 a report's markdown, then the same file as a dashboard
//   02 a block opened to its hledger command and the entries behind it
//   03 a chart changed in the block editor
//   04 another report as slides
//   05 Metrics: a run typed into quick log
//   06 end card
//
// Reporter writes the samples itself (Open sample…) and moves their dates to
// end today, so the clock is the real one: hledger reads it, not the page's.
import {readFileSync, rmSync} from "node:fs";
import {join, resolve} from "node:path";
import {expect, test as base, type Page} from "@playwright/test";
import {finishMotion} from "../docs-screenshots/harness";
import {REPORTER_HOME, REPORTER_PORT, REPORTER_TOKEN} from "../playwright.demo-reporter.config";
import {editorHtml, endCardHtml} from "./cards";
import {caption, installKeyChips} from "./overlay";
import {record} from "./recorder";

const REPO = resolve(import.meta.dirname, "../..");
const OUT = resolve(REPO, "target/demo-video-reporter");
/** Where the server writes a sample (macOS cache, else XDG). */
const sampleDir = (id: string): string => join(REPORTER_HOME, process.platform === "darwin" ? "Library/Caches" : ".cache", "ledgeline/reporter-samples", id);

const test = base.extend({
    page: async ({page}, use) => {
        await installKeyChips(page);
        await use(page);
    },
});

/** Longer than a key chip stays: a shot starts without the keys that set it up. */
const CHIPS_GONE = 1_600;

const beat = (page: Page, ms: number) => page.waitForTimeout(ms);
const shotDir = (name: string) => resolve(OUT, name);
const frame = (page: Page) => page.frameLocator('[data-testid="report-frame"]');

async function rendered(page: Page): Promise<void> {
    await expect(frame(page).locator(".lr-block").first()).toBeVisible();
    await expect(frame(page).locator('.lr-block[aria-busy="true"]')).toHaveCount(0, {timeout: 20_000});
}

/** Opens sample `id` (writing it), which lands on its first dashboard. */
async function openSample(page: Page, id: string): Promise<void> {
    await page.goto(`http://127.0.0.1:${REPORTER_PORT}/app/#token=${REPORTER_TOKEN}`);
    await expect(page.getByTestId("top-bar")).toBeVisible();
    await expect(page.getByTestId("folder-name")).not.toHaveText("No folder");
    await page.keyboard.press("ControlOrMeta+Shift+P");
    await page.keyboard.type("Open sample");
    await page.keyboard.press("Enter");
    await page.getByTestId(`sample-${id}`).focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("folder-name")).toHaveText(id);
    await rendered(page);
    await finishMotion(page);
}

test.describe.configure({mode: "serial"});
test.beforeAll(() => rmSync(OUT, {recursive: true, force: true}));

test("01 markdown to dashboard", async ({page, context}) => {
    await openSample(page, "money");
    const text = readFileSync(join(sampleDir("money"), "reports/business-snapshot.md"), "utf8")
        .split("\n")
        .slice(0, 17);
    const editor = await context.newPage();
    await editor.setContent(editorHtml(text, text.length, "~/books/reports/business-snapshot.md", "note"));
    const first = await record(editor, shotDir("01-markdown"));
    await caption(editor, "A report is a markdown file with hledger commands in it");
    await beat(editor, 2600);
    await first.stop();
    await editor.close();

    await beat(page, CHIPS_GONE);
    const rec = await record(page, shotDir("02-dashboard"));
    await caption(page, "Reporter draws it as a live dashboard");
    await beat(page, 2600);
    await rec.stop();
});

test("02 behind the number", async ({page}) => {
    await openSample(page, "money");
    await beat(page, CHIPS_GONE);
    const rec = await record(page, shotDir("03-expand"));
    await caption(page, "Open any number to see the entries behind it");
    await beat(page, 500);
    await page.keyboard.press("j");
    await beat(page, 600);
    await page.keyboard.press("f");
    await expect(page.getByTestId("expand-sheet")).toBeVisible();
    await beat(page, 1200);
    await page.keyboard.press("s");
    await beat(page, 1900);
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("expand-sheet")).toBeHidden();
    await beat(page, 300);
    await rec.stop();
});

test("03 change a chart", async ({page}) => {
    await openSample(page, "health");
    await frame(page).locator("body").press("Escape");
    for (let i = 0; i < 3; i += 1) await page.keyboard.press("j");
    await expect(frame(page).locator(".lr-block.lr-focused")).toHaveAttribute("data-ordinal", "2");
    await beat(page, CHIPS_GONE);
    const rec = await record(page, shotDir("04-edit"));
    await caption(page, "Pick another chart; the file changes to match");
    await beat(page, 500);
    await page.keyboard.press("e");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await beat(page, 900);
    await page.keyboard.press("ControlOrMeta+2");
    await expect(page.getByTestId("display-panel")).toBeVisible();
    await beat(page, 900);
    await page.getByTestId("type-Line").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("type-Line")).toHaveAttribute("aria-selected", "true");
    await beat(page, 1200);
    await page.keyboard.press("ControlOrMeta+s");
    await expect(page.getByTestId("block-editor")).toBeHidden();
    await rendered(page);
    await beat(page, 1200);
    await rec.stop();
});

test("04 slides", async ({page}) => {
    await openSample(page, "money");
    await page.keyboard.press("b");
    await expect(page.getByTestId("browse-drawer")).toBeVisible();
    await page.keyboard.type("standup");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("report-title")).toHaveText("Weekly standup");
    const present = frame(page).locator(".reveal .slides section.present");
    await expect(present).toContainText("Weekly standup");
    // The slides handle the arrow keys, so their frame needs the focus.
    await frame(page)
        .locator("body")
        .evaluate(() => window.focus());
    await beat(page, CHIPS_GONE);
    const rec = await record(page, shotDir("05-slides"));
    await caption(page, "The same kind of file, as slides for Monday's meeting");
    await beat(page, 900);
    for (const title of ["Money in, money out", "Who owes us", "Bills to pay"]) {
        await page.keyboard.press("ArrowRight");
        await expect(present).toContainText(title);
        await beat(page, 1300);
    }
    await rec.stop();
});

test("05 quick log", async ({page}) => {
    await openSample(page, "health");
    await page.keyboard.press("g");
    await page.keyboard.press("m");
    await expect(page.getByTestId("track-today")).toBeVisible();
    // Only the runs: the card the shot logs to.
    await expect(page.getByTestId("metrics-filter")).toBeFocused();
    await page.keyboard.type("run");
    await page.keyboard.press("ArrowDown"); // to the cards; Escape would clear the filter
    await expect(page.getByTestId("tracker-card")).toHaveCount(1);
    await finishMotion(page);
    await beat(page, CHIPS_GONE);
    const rec = await record(page, shotDir("06-log"));
    await caption(page, "Track anything: type it, and it's in the journal");
    await beat(page, 1100);
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    await expect(box.getByTestId("quick-log-input")).toBeFocused();
    await page.keyboard.type("4.5 run ; river path", {delay: 60});
    await expect(box.getByTestId("quick-log-preview")).toContainText("fitness:run");
    await beat(page, 1200);
    await page.keyboard.press("Enter");
    await expect(box).toBeHidden();
    await beat(page, 1700);
    await rec.stop();
});

test("06 end card", async ({page}) => {
    const icon = readFileSync(resolve(REPO, "reporter/web/static/ledgeline-reporter-icon.svg"), "utf8");
    await page.setContent(endCardHtml({icon, name: "Ledgeline Reporter", tagline: "Dashboards for anything you keep in hledger."}));
    const rec = await record(page, shotDir("07-end"));
    await page.evaluate(() => document.body.classList.add("in"));
    await beat(page, 1900);
    await rec.stop();
});
