// The block editor and report creation (plan 57 §7, phase 5), by keyboard,
// on the `editor` fixture copy (port 5183): each spec edits its own report
// and checks the file on disk. Specs run in order; the copy is fresh per run.
import {appendFileSync, existsSync, readFileSync, writeFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {EDITOR_COPY, EDITOR_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const mod = process.platform === "darwin" ? "Meta" : "Control";
const file = (path: string): string => readFileSync(join(EDITOR_COPY, path), "utf8");

/** Focus the report frame and move to block `n` (1-based) with `j`. */
async function focusBlock(page: Page, n: number): Promise<void> {
    await blocksRendered(page);
    // Focus the page without a click: a click inside a block selects it.
    await reportFrame(page).locator("body").press("Escape");
    for (let i = 0; i < n; i++) await page.keyboard.press("j");
    // The last `j` has landed (its round trip to the page can arrive late and
    // take the focus back from a dialog opened just after).
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveAttribute("data-ordinal", String(n - 1));
}

/** Replace the raw source field's text by typing. */
async function typeSource(page: Page, text: string): Promise<void> {
    const raw = page.getByTestId("raw-source");
    await raw.focus();
    await page.keyboard.press(`${mod}+a`);
    await page.keyboard.type(text);
}

test.describe.configure({mode: "serial"});

test("e edits a block, the builder and the raw source stay in step, mod+s rewrites the file", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    const before = file("reports/edit-me.md");
    await focusBlock(page, 1);
    await page.keyboard.press("e");
    const drawer = page.getByTestId("block-editor");
    await expect(drawer).toBeVisible();
    await expect(page.getByTestId("builder-accounts")).toHaveValue("expenses");

    // A raw edit the validator refuses shows its error inline.
    await typeSource(page, "bal expenses --forec");
    await expect(page.getByTestId("source-error")).toContainText("abbreviated");

    // A valid one fills the builder, and the preview draws it.
    await typeSource(page, "bal expenses -M -b 2026-10 -e 2026-12");
    await expect(page.getByTestId("source-error")).toHaveText("");
    await expect(page.getByTestId("builder-interval")).toHaveValue("monthly");
    await expect(page.getByTestId("editor-preview").locator("svg").first()).toBeVisible();

    // The Display tab: the gallery draws this block's data; Bar replaces Pie.
    await page.keyboard.press(`${mod}+2`);
    await expect(page.getByTestId("display-panel")).toBeVisible();
    await page.getByTestId("type-Bar").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("type-Bar")).toHaveAttribute("aria-selected", "true");

    await page.keyboard.press(`${mod}+s`);
    await expect(drawer).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Saved the block");
    const after = file("reports/edit-me.md");
    expect(after).toContain("```ledgeline-report\nbal expenses -M -b 2026-10 -e 2026-12\n\nBar\n```");
    // Only that block changed: the prose and the other block are as they were.
    expect(after.replace(/```ledgeline-report\nbal expenses[^`]*```/, "")).toBe(before.replace(/```ledgeline-report\nbal expenses[^`]*```/, ""));
});

test("Escape asks before discarding changes", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await focusBlock(page, 2);
    await page.keyboard.press("e");
    await typeSource(page, "bal income -Q");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("confirm-discard")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("block-editor")).toBeHidden();
    expect(file("reports/edit-me.md")).toContain("bal income -M -b 2026-10 -e 2026-12");
});

test("n adds a tracker's block as its own section; alt+↑ moves it; mod+Backspace deletes it", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/dashboard.md");
    await focusBlock(page, 2);
    await page.keyboard.press("n");
    const dialog = page.getByTestId("add-block");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("add-tracker-fitness:run")).toBeVisible();
    await expect(page.getByTestId("add-filter")).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(page.locator("#add-block-1")).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Added the block");
    let text = file("reports/dashboard.md");
    expect(text.match(/^---$/gm)?.length).toBe(4); // frontmatter (2) and two rules
    expect(text).toContain('bal fitness:run -W -b "12 weeks ago"');

    // The new block has the focus after the page reloads; it moves up past
    // the Bar block's section.
    await blocksRendered(page);
    await expect(reportFrame(page).locator(".lr-block.lr-focused")).toHaveCount(1);
    await page.keyboard.press("Alt+ArrowUp");
    await expect(page.getByTestId("notice")).toContainText("Moved the block up");
    text = file("reports/dashboard.md");
    expect(text.indexOf('-W -b "12 weeks ago"')).toBeLessThan(text.indexOf("bal fitness:run -M"));

    await blocksRendered(page);
    await page.keyboard.press(`${mod}+Backspace`);
    await expect(page.getByTestId("confirm-delete")).toBeVisible();
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("notice")).toContainText("Deleted the block");
    text = file("reports/dashboard.md");
    expect(text).not.toContain("12 weeks ago");
    expect(text.match(/^---$/gm)?.length).toBe(3);
});

test("mod+n makes a report from a preset", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await page.keyboard.press(`${mod}+n`);
    const dialog = page.getByTestId("new-report");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("new-title")).toBeFocused();
    await page.keyboard.type("Weekly numbers");
    // The kinds load after the dialog opens; Enter before them does nothing.
    await expect(page.getByTestId("new-preset-kpi-row")).toBeVisible();
    // Document, one column, two columns, KPI row.
    for (let i = 0; i < 3; i++) await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("report-title")).toHaveText("Weekly numbers");
    const text = file("reports/weekly-numbers.md");
    expect(text).toContain("journal: ../all.journal");
    expect(text).toContain(`grid-template: '"k1 k2 k3" "main main side" / 1fr 1fr 1fr'`);
    await blocksRendered(page);
});

test("a gallery report is copied into the folder and opens in the editor", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await page.keyboard.press(`${mod}+n`);
    await expect(page.getByTestId("new-report")).toBeVisible();
    await page.getByTestId("new-gallery-spending").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("report-title")).toHaveText("Spending");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    expect(file("reports/spending.md")).toContain("journal: ../all.journal");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("block-editor")).toBeHidden();
});

test("a block that stops using an args file keeps it and offers Delete when nothing else names it", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/args.md");
    expect(existsSync(join(EDITOR_COPY, "shared/range.args"))).toBe(true);
    await focusBlock(page, 1);
    await page.keyboard.press("e");
    await expect(page.getByTestId("args-note")).toContainText("@../shared/range.args");
    // The builder holds the file's arguments; changing it writes them in.
    const interval = page.getByTestId("builder-interval");
    await expect(interval).toHaveValue("monthly");
    await interval.selectOption("weekly");
    await expect(page.getByTestId("raw-source")).toHaveValue("bal expenses -W -b 2026-10 -e 2026-12");
    await page.keyboard.press(`${mod}+s`);
    // The save never deletes it: a notice says it is no longer used.
    const notice = page.getByTestId("unused-args-notice");
    await expect(notice).toContainText("shared/range.args is no longer used");
    expect(existsSync(join(EDITOR_COPY, "shared/range.args"))).toBe(true);
    expect(file("reports/args.md")).toContain("bal expenses -W -b 2026-10 -e 2026-12\n\nBar\n  stacked\n```");
    // Delete, by keyboard: the file goes and the notice with it.
    await notice.getByTestId("unused-args-delete").focus();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("notice")).toContainText("Deleted shared/range.args");
    await expect(notice).toBeHidden();
    expect(existsSync(join(EDITOR_COPY, "shared/range.args"))).toBe(false);
});

test("E opens the report source; mod+s saves it", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/edit-me.md");
    await blocksRendered(page);
    await page.keyboard.press("E");
    await expect(page.getByTestId("source-view")).toBeVisible();
    const editorText = page.getByTestId("source-editor-text");
    await expect(editorText).toBeFocused();
    await page.keyboard.press(`${mod}+End`);
    await page.keyboard.type("\nA closing line.\n");
    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("source-view")).toBeHidden();
    expect(file("reports/edit-me.md")).toContain("A closing line.");
});

test("the Blocks menu: Layout, Add block, and Edit for each block by its name", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/dashboard.md");
    await blocksRendered(page);
    const bar = page.getByTestId("reports-bar");
    await bar.locator('[data-action="blocks-menu"]').click();
    const menu = page.getByTestId("blocks-menu");
    await expect(menu).toBeVisible();
    await expect(menu.locator('[data-action="report.layout"]')).toHaveText("Layout");
    await expect(menu.locator('[data-action="new-block"]')).toBeVisible();
    const edits = menu.getByTestId("blocks-menu-edit");
    await expect(edits.first()).toHaveText(/^Edit \S/);
    const count = await edits.count();
    expect(count).toBeGreaterThan(1);
    // Named for people, not by id.
    for (const text of await edits.allTextContents()) expect(text).not.toMatch(/lr-[0-9a-f]{8}/);
    await edits.nth(1).click();
    await expect(menu).toBeHidden();
    await expect(page.getByTestId("block-editor")).toBeVisible();
});

test("Remember the last viewed report: off by default, saved in ledgeline.toml, reopens the report", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL);
    const box = page.getByTestId("remember-last-report");
    await expect(page.getByTestId("no-report")).toBeVisible();
    await expect(box).not.toBeChecked();
    await box.check();
    await expect.poll(() => (existsSync(join(EDITOR_COPY, "ledgeline.toml")) ? file("ledgeline.toml") : "")).toContain("remember-last-report = true");

    await openApp(page, EDITOR_SERVER_URL, "reports/args.md");
    await expect(page.getByTestId("report-title")).toBeVisible();
    // Starting again with no report named: the last one opens.
    await openApp(page, EDITOR_SERVER_URL);
    await expect(page).toHaveURL(/report=reports%2Fargs\.md/);

    // Off again, from Settings → General.
    await page.keyboard.press("ControlOrMeta+,");
    await expect(page.getByTestId("settings")).toBeVisible();
    await page.getByTestId("remember-last-report").uncheck();
    await expect.poll(() => file("ledgeline.toml")).toContain("remember-last-report = false");
    await openApp(page, EDITOR_SERVER_URL);
    await expect(page.getByTestId("no-report")).toBeVisible();
});

test("one ring: j/k selects a block without a second ring on its chart, and the editor's tabs draw none", async ({page}) => {
    await openApp(page, EDITOR_SERVER_URL, "reports/spans.md");
    await focusBlock(page, 1);
    const svg = reportFrame(page).locator(".lr-block.lr-focused svg").first();
    await expect.poll(() => svg.evaluate((el) => el === el.ownerDocument.activeElement)).toBe(true);
    expect(await svg.evaluate((el) => getComputedStyle(el).outlineStyle)).toBe("none");
    await page.keyboard.press("e");
    const tab = page.getByTestId("tab-source");
    await expect(tab).toBeVisible();
    expect(await tab.evaluate((el) => getComputedStyle(el).outlineStyle)).toBe("none");
});

// Decisions 2026-12-09 (item 2): saves after the file changed on disk. Each
// spec writes its own report and journal (so the fixture's listing is
// unchanged for the specs above, and each report starts its own
// `snapshots: auto` window).
const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 1_500));

/** Write `reports/<name>.md` (two blocks, `snapshots: auto`) over its own journal; no snapshot yet. Returns the report's path and the journal's file. */
async function writeOnDisk(base: string): Promise<{path: string; journal: string}> {
    // Under load a journal's watcher burst can land after its report exists
    // and write a snapshot at once (which also starts the report's 10-minute
    // throttle). Then start over under a fresh name until one starts clean.
    for (let attempt = 1; ; attempt++) {
        const name = attempt === 1 ? base : `${base}-${attempt}`;
        const journal = join(EDITOR_COPY, `reports/${name}.journal`);
        const path = `reports/${name}.md`;
        // The journal first, alone: nothing reads it yet, so no snapshot is written.
        writeFileSync(journal, "; Invented.\n2026-10-05 Grocer\n    expenses:food      $10.00\n    assets:checking\n");
        await settle();
        // A report's own file changing never starts an auto write.
        writeFileSync(
            join(EDITOR_COPY, path),
            `---\ntype: report\ntitle: ${name}\njournal: ${name}.journal\nsnapshots: auto\n---\n\n` +
                "```ledgeline-report\nbal expenses -b 2026-10 -e 2027-01\n```\n\nBetween.\n\n" +
                "```ledgeline-report\nbal assets -b 2026-10 -e 2027-01\n```\n"
        );
        await settle();
        if (!file(path).includes("ledgeline-report:begin") || attempt >= 4) {
            expect(file(path)).not.toContain("ledgeline-report:begin");
            return {path, journal};
        }
    }
}

test("a block save still works after an auto snapshot and an outside edit changed the file", async ({page}) => {
    const {path, journal} = await writeOnDisk("on-disk-block");
    await openApp(page, EDITOR_SERVER_URL, path);
    await focusBlock(page, 2);
    await page.keyboard.press("e");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await typeSource(page, "bal assets -M -b 2026-10 -e 2027-01");
    await expect(page.getByTestId("source-error")).toHaveText("");

    // The journal changes while the drawer is open: snapshots: auto writes into the report…
    appendFileSync(journal, "\n2026-11-05 Grocer\n    expenses:food      $5.00\n    assets:checking\n");
    await expect.poll(() => file(path), {timeout: 30_000}).toContain("ledgeline-report:begin");
    // …and someone edits the prose elsewhere.
    writeFileSync(join(EDITOR_COPY, path), file(path).replace("Between.", "Between, edited elsewhere."));

    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("block-editor")).toBeHidden();
    await expect(page.getByTestId("editor-conflict")).toHaveCount(0);
    const text = file(path);
    expect(text).toContain("bal assets -M -b 2026-10 -e 2027-01\n```");
    expect(text).toContain("Between, edited elsewhere.");
    expect(text).toContain("ledgeline-report:begin");
});

test("a block changed on disk while it was edited: Copy my text, then Reload, by keyboard", async ({page}) => {
    const {path} = await writeOnDisk("on-disk-conflict");
    await openApp(page, EDITOR_SERVER_URL, path);
    await focusBlock(page, 2);
    await page.keyboard.press("e");
    await expect(page.getByTestId("block-editor")).toBeVisible();
    await typeSource(page, "bal assets -W -b 2026-10 -e 2027-01");
    await expect(page.getByTestId("source-error")).toHaveText("");
    // The same block, changed elsewhere.
    writeFileSync(join(EDITOR_COPY, path), file(path).replace("bal assets -b", "bal assets -Y -b"));

    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("editor-conflict")).toBeVisible();
    // The panel has the focus, on the safe button.
    await expect(page.getByTestId("editor-conflict-copy")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain("bal assets -W -b 2026-10 -e 2027-01");
    expect(file(path)).toContain("bal assets -Y -b");

    await page.keyboard.press("Tab");
    await expect(page.getByTestId("editor-conflict-reload")).toBeFocused();
    await page.keyboard.press("Enter");
    // The drawer again, over the block as it is on disk now.
    await expect(page.getByTestId("editor-conflict")).toHaveCount(0);
    await expect(page.getByTestId("raw-source")).toHaveValue("bal assets -Y -b 2026-10 -e 2027-01");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("block-editor")).toBeHidden();
});

test("E: a source save after an auto snapshot keeps the user's text and the new snapshot", async ({page}) => {
    const {path, journal} = await writeOnDisk("on-disk-source");
    await openApp(page, EDITOR_SERVER_URL, path);
    await blocksRendered(page);
    await page.keyboard.press("E");
    await expect(page.getByTestId("source-view")).toBeVisible();
    await expect(page.getByTestId("source-editor-text")).toBeFocused();
    await page.keyboard.press(`${mod}+End`);
    await page.keyboard.type("\nAdded in the source view.\n");
    appendFileSync(journal, "\n2026-12-05 Grocer\n    expenses:food      $7.00\n    assets:checking\n");
    await expect.poll(() => file(path), {timeout: 30_000}).toContain("ledgeline-report:begin");
    await page.keyboard.press(`${mod}+s`);
    await expect(page.getByTestId("source-view")).toBeHidden();
    const text = file(path);
    expect(text).toContain("Added in the source view.");
    expect(text).toContain("ledgeline-report:begin");
});
