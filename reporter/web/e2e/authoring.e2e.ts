// Report authoring, keyboard-only, on the `editor`
// fixture copy (port 5183). The specs make their own report first and work
// on it, so editor.e2e.ts's reports and counts are untouched. Specs run in
// order. Run with `just reporter-e2e`.
import {existsSync, readFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {EDITOR_COPY, EDITOR_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const mod = process.platform === "darwin" ? "Meta" : "Control";
const file = (path: string): string => readFileSync(join(EDITOR_COPY, path), "utf8");
const WALK = "reports/authoring-walk.md";

/** Run a palette action by typing its label. */
async function palette(page: Page, label: string): Promise<void> {
    await page.keyboard.press(`${mod}+Shift+P`);
    await page.keyboard.type(label);
    await page.keyboard.press("Enter");
}

/** Focus the frame and move to block `n` (1-based) with `j`. */
async function focusBlock(page: Page, n: number): Promise<void> {
    await blocksRendered(page);
    await reportFrame(page).locator("body").press("Escape");
    for (let i = 0; i < n; i++) await page.keyboard.press("j");
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveCount(1);
}

test.describe.configure({mode: "serial"});

test("new report: name, folder and journals, then a block from the guided builder shows", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await page.keyboard.press(`${mod}+n`);
    const dialog = page.getByTestId("new-report");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("new-title")).toBeFocused();
    await page.keyboard.type("Authoring walk");
    // The file name follows the title; the folder is the current report's.
    await expect(page.getByTestId("new-name")).toHaveValue("authoring-walk.md");
    await expect(page.getByTestId("new-folder")).toHaveValue("reports");
    // The journals: the folder's main one is ticked.
    await expect(page.getByTestId("journal-all.journal")).toBeChecked();
    await page.getByTestId("journal-filter").focus();
    await page.keyboard.type("all");
    await expect(page.getByTestId("journal-all.journal")).toBeVisible();
    // Enter in the checklist creates with the selected layout (Document).
    await expect(page.getByTestId("new-preset-document")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("report-title")).toHaveText("Authoring walk");
    // Written relative to the report, never from the root.
    expect(file(WALK)).toContain("journal: ../all.journal\n");
    await blocksRendered(page);
    const before = await reportFrame(page).locator(".lr-block").count();

    // A new block, built with the guided builder.
    await page.keyboard.press("n");
    await expect(page.getByTestId("add-filter")).toBeFocused();
    await page.keyboard.press("Enter"); // "A new block…"
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await page.getByTestId("builder-account-filter").focus();
    await page.keyboard.type("expenses");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("builder-accounts")).toHaveValue("expenses");
    await page.getByTestId("builder-measure-change").focus();
    await page.keyboard.press("Space");
    await page.getByTestId("builder-interval").selectOption("monthly");
    await page.getByTestId("builder-when").selectOption({label: "Since 6 months ago"});
    await expect(page.getByTestId("source-error")).toHaveText("");
    await expect(page.getByTestId("raw-source")).toHaveValue(/^bal expenses/);
    await expect(page.getByTestId("editor-preview").locator("svg, table").first()).toBeVisible();
    await page.keyboard.press(`${mod}+2`);
    await page.getByTestId("type-Bar").focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("block-editor")).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Added the block");
    expect(file(WALK)).toMatch(/```ledgeline-report\nbal expenses[^\n]*\n\nBar\n```/);
    // the new block is on the page, not only in the file.
    await expect(reportFrame(page).locator(".lr-block")).toHaveCount(before + 1);
    await blocksRendered(page);
});

test("a tracker's block added from the filtered list appears at once", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await blocksRendered(page);
    const before = await reportFrame(page).locator(".lr-block").count();
    await page.keyboard.press("n");
    const filter = page.getByTestId("add-filter");
    await expect(filter).toBeFocused();
    // Typing filters the trackers and picks the first match.
    await page.keyboard.type("nothing like it");
    await expect(page.getByTestId("add-block")).toContainText("Nothing matches");
    await page.keyboard.press(`${mod}+a`);
    await page.keyboard.type("run");
    await expect(page.getByTestId("add-tracker-fitness:run")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("notice")).toContainText("Added the block");
    await expect(reportFrame(page).locator(".lr-block")).toHaveCount(before + 1);
    expect(file(WALK)).toContain("fitness:run");
});

test("ready-made blocks: one in two keys, and Spending by tag asks which", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await blocksRendered(page);
    const before = await reportFrame(page).locator(".lr-block").count();
    await page.keyboard.press("n");
    await expect(page.getByTestId("add-ready-top-payees")).toBeVisible();
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("notice")).toContainText("Added the block");
    await expect(reportFrame(page).locator(".lr-block")).toHaveCount(before + 1);
    await blocksRendered(page);
    expect(file(WALK)).toContain('bal type:X -b "this year" --pivot payee\n\nTop\n');

    await page.keyboard.press("n");
    const dialog = page.getByTestId("add-block");
    await expect(page.getByTestId("add-filter")).toBeFocused();
    await expect(page.getByTestId("add-ready-spending-by-tag")).toBeVisible();
    await page.keyboard.type("by tag");
    await page.keyboard.press("Enter");
    await expect(dialog).toContainText("Spending by which tag?");
    await expect(page.getByTestId("add-tag-color")).toBeVisible();
    // Escape goes back to the blocks, and then closes.
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("add-ready-top-payees")).toBeVisible();
    await page.keyboard.type("by tag");
    await page.keyboard.press("Enter");
    await page.keyboard.type("col");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(reportFrame(page).locator(".lr-block")).toHaveCount(before + 2);
    await blocksRendered(page);
    expect(file(WALK)).toContain('bal type:X tag:^color$ -b "this year" --pivot color\n\nTop\n');
});

test("the focus ring shows only while navigating by keyboard", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await focusBlock(page, 1);
    const ring = () =>
        reportFrame(page)
            .locator(".lr-block.lr-focused")
            .evaluate((el) => getComputedStyle(el).boxShadow);
    expect(await ring()).not.toBe("none");
    // A write made with the mouse refocuses its block without a ring.
    await page.keyboard.press("e");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    // A real change (an unchanged block writes nothing, and nothing reloads).
    await page.getByTestId("raw-source").focus();
    await page.keyboard.press("End");
    await page.keyboard.type(" -E");
    await expect(page.getByTestId("source-error")).toHaveText("");
    await page.getByTestId("editor-save").click();
    await expect(page.getByTestId("block-editor")).toBeHidden();
    await blocksRendered(page);
    await expect(reportFrame(page).locator("html")).not.toHaveAttribute("data-lr-nav", "keys");
    // Focused for the keys (`e` edits it again) but not marked.
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveCount(0);
    await expect(reportFrame(page).locator(".lr-block").first()).toHaveCSS("box-shadow", "none");
    // Back on the keyboard, the ring is back.
    await page.keyboard.press("j");
    await expect(reportFrame(page).locator("html")).toHaveAttribute("data-lr-nav", "keys");
    await expect.poll(ring).not.toBe("none");
});

test("a click selects a block for e and f; each block has Edit and Expand buttons", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await blocksRendered(page);
    const block = reportFrame(page).locator(".lr-block").first();
    // Clear of the top-left move arrows.
    await block.locator(".lr-body").click({position: {x: 80, y: 30}});
    await expect(block).toHaveClass(/lr-focused/);
    await page.keyboard.press("e");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("block-editor")).toBeHidden();
    // The toolbar's Edit button opens the same editor.
    await block.hover();
    await block.locator(".lr-tool", {hasText: "Edit"}).click();
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await page.keyboard.press("Escape");
});

test("expand fills the window, and Show entries lists the transactions", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/expand-me.md");
    await focusBlock(page, 1);
    await page.keyboard.press("f");
    const sheet = page.getByTestId("expand-sheet");
    await expect(sheet).toBeVisible();
    const box = await sheet.locator(".modal-box").boundingBox();
    const viewport = page.viewportSize();
    expect(box?.width).toBeGreaterThan((viewport?.width ?? 0) * 0.95);
    await page.keyboard.press("s");
    const entries = page.getByTestId("expand-entries-table");
    await expect(entries).toBeVisible();
    await expect(entries).toContainText("Grocer");
    await expect(page.getByTestId("expand-command")).toContainText("print");
    await page.keyboard.press("s");
    await expect(entries).toBeHidden();
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();
});

test("the journal chooser writes journal: relative to the report", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await blocksRendered(page);
    await palette(page, "Choose the report's journals");
    const chooser = page.getByTestId("journal-chooser");
    await expect(chooser).toBeVisible();
    await expect(page.getByTestId("journal-filter")).toBeFocused();
    await expect(page.getByTestId("journal-all.journal")).toBeChecked();
    await page.keyboard.press("Enter");
    await expect(chooser).toBeHidden();
    expect(file(WALK)).toContain("journal: ../all.journal\n");
});

test("rename/move keeps the journal resolving", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, WALK);
    await blocksRendered(page);
    await palette(page, "Rename or move the report");
    const dialog = page.getByTestId("rename-report");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("rename-name")).toBeFocused();
    await page.keyboard.press(`${mod}+a`);
    await page.keyboard.type("walk-at-the-top.md");
    await page.getByTestId("rename-folder").selectOption("");
    await page.getByTestId("rename-name").focus();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Moved to walk-at-the-top.md");
    expect(existsSync(join(EDITOR_COPY, WALK))).toBe(false);
    expect(file("walk-at-the-top.md")).toContain("journal: all.journal\n");
    await blocksRendered(page);
    await expect(reportFrame(page).locator(".lr-block .lr-error")).toHaveCount(0);
});
