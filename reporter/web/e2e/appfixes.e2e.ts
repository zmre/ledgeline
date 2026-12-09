// The 2026-12-08 app fixes (reporter/PLAN.md, "MERGE SEAM (app fixes)"):
// slides that advance on their own, a move that rewrites a report's
// relative paths, and `snapshots: auto` writing after a journal changes.
//
// Each spec writes its own report into a server's scratch copy, so the
// fixtures' reports and counts are untouched:
//   - slides and the move: the `editor` copy (port 5183);
//   - auto snapshots: the `live` copy (port 5182), whose journals the
//     live spec appends to as well.
import {appendFileSync, existsSync, readFileSync, writeFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {EDITOR_COPY, EDITOR_SERVER_URL, LIVE_COPY} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const mod = process.platform === "darwin" ? "Meta" : "Control";
const editorFile = (path: string): string => readFileSync(join(EDITOR_COPY, path), "utf8");

const BLOCK = "```ledgeline-report\nbal expenses -b 2026-10 -e 2026-12\n```\n";

/** A three-slide deck; `advance` is its `slide-advance:` line, if any. */
function deck(title: string, advance: string | null): string {
    const head = `---\ntype: report\ntitle: ${title}\njournal: ../all.journal\nstyle: slides\n${advance === null ? "" : `slide-advance: ${advance}\n`}---\n`;
    return `${head}\n## One\n\n${BLOCK}\n---\n\n## Two\n\nSecond slide.\n\n---\n\n## Three\n\nThird slide.\n`;
}

/** The slide Reveal shows (its horizontal index). */
async function slideIndex(page: Page): Promise<number> {
    const handle = await page.locator('[data-testid="report-frame"]').elementHandle();
    const win = await handle!.contentFrame();
    return win!.evaluate(() => (window as unknown as {Reveal: {getIndices: () => {h: number}}}).Reveal.getIndices().h);
}

test.describe.configure({mode: "serial"});

test("slide-advance plays the deck, loops, pauses on the user's own move, and a toggles it", async ({page}) => {
    writeFileSync(join(EDITOR_COPY, "reports/deck-auto.md"), deck("Deck that plays", "1"));
    await openApp(page, EDITOR_SERVER_URL, "reports/deck-auto.md");
    const frame = reportFrame(page);
    const button = frame.getByTestId("slideshow");
    await expect(button).toBeVisible({timeout: 15_000});
    await expect(button).toHaveAttribute("aria-pressed", "true");
    await expect(button).toContainText("1s");
    // It moves on by itself, and back to the first after the last.
    await expect.poll(() => slideIndex(page), {timeout: 5_000}).toBe(1);
    await expect.poll(() => slideIndex(page), {timeout: 5_000}).toBe(2);
    await expect.poll(() => slideIndex(page), {timeout: 5_000}).toBe(0);
    // The user's own move pauses it (keys reach the deck once the page has
    // the focus: a click on the slide).
    await frame.locator(".reveal").click({position: {x: 20, y: 20}});
    await page.keyboard.press("ArrowRight");
    await expect(button).toHaveAttribute("aria-pressed", "false");
    const at = await slideIndex(page);
    await page.waitForTimeout(2_000);
    expect(await slideIndex(page)).toBe(at);
    // `a` goes through the app's keymap and plays it again; again pauses.
    await frame.locator("body").press("a");
    await expect(button).toHaveAttribute("aria-pressed", "true");
    await frame.locator("body").press("a");
    await expect(button).toHaveAttribute("aria-pressed", "false");
    // A click on the button does the same.
    await button.click();
    await expect(button).toHaveAttribute("aria-pressed", "true");
    await button.click();
    await expect(button).toHaveAttribute("aria-pressed", "false");
    // The help sheet lists it.
    await frame.locator("body").press("?");
    await expect(page.getByTestId("key-help")).toContainText("Play or pause the slides");
    await page.keyboard.press("Escape");
});

test("without slide-advance the deck opens paused, plays every 10 s, and the button never prints", async ({page}) => {
    writeFileSync(join(EDITOR_COPY, "reports/deck-paused.md"), deck("Deck that waits", null));
    await openApp(page, EDITOR_SERVER_URL, "reports/deck-paused.md");
    const frame = reportFrame(page);
    const button = frame.getByTestId("slideshow");
    await expect(button).toBeVisible({timeout: 15_000});
    await expect(button).toHaveAttribute("aria-pressed", "false");
    await expect(button).toContainText("10s");
    await page.waitForTimeout(1_500);
    expect(await slideIndex(page)).toBe(0);
    // Print hides it (the frame's own media).
    const handle = await page.locator('[data-testid="report-frame"]').elementHandle();
    const win = await handle!.contentFrame();
    await page.emulateMedia({media: "print"});
    expect(await win!.evaluate(() => getComputedStyle(document.querySelector(".lr-slideshow")!).display)).toBe("none");
    await page.emulateMedia({media: "screen"});
});

test("moving a report to another folder rewrites its args, links and journal", async ({page}) => {
    const report = "reports/move-me.md";
    // Its own args file: editor.e2e deletes shared/range.args when nothing names it.
    writeFileSync(join(EDITOR_COPY, "shared/move-me.args"), "-b\n2026-10\n-e\n2026-12\n");
    writeFileSync(
        join(EDITOR_COPY, report),
        "---\ntype: report\ntitle: Move me\njournal: ../all.journal\n---\n\nSee [the args report](args.md).\n\n```ledgeline-report\nbal @../shared/move-me.args\n\nBar\n```\n"
    );
    await openApp(page, EDITOR_SERVER_URL, report);
    await blocksRendered(page);
    await page.keyboard.press(`${mod}+Shift+P`);
    await page.keyboard.type("Rename or move the report");
    await page.keyboard.press("Enter");
    const dialog = page.getByTestId("rename-report");
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("rename-name")).toBeFocused();
    await page.getByTestId("rename-folder").selectOption("");
    await page.getByTestId("rename-name").focus();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Moved to move-me.md");
    await expect(page.getByTestId("notice")).toContainText("3 paths rewritten");
    expect(existsSync(join(EDITOR_COPY, report))).toBe(false);
    const text = editorFile("move-me.md");
    expect(text).toContain("journal: all.journal\n");
    expect(text).toContain("bal @shared/move-me.args\n");
    expect(text).toContain("[the args report](reports/args.md)");
    // The block still runs from its new folder.
    await blocksRendered(page);
    await expect(reportFrame(page).locator(".lr-block .lr-error")).toHaveCount(0);
});

test("snapshots: auto writes the snapshot after a journal changes, then waits out its window", async () => {
    const report = join(LIVE_COPY, "reports/auto-snapshots.md");
    writeFileSync(
        report,
        "---\ntype: report\ntitle: Auto snapshots\njournal: ../all.journal\nsnapshots: auto\n---\n\n```ledgeline-report\nbal expenses:food -b 2026-09 -e 2027-01\n```\n"
    );
    // The report's own file changing never starts a write.
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    expect(readFileSync(report, "utf8")).not.toContain("ledgeline-report:begin");
    appendFileSync(join(LIVE_COPY, "money.journal"), "\n2026-12-01 groceries\n    expenses:food      $12.34\n    assets:checking\n");
    await expect.poll(() => readFileSync(report, "utf8"), {timeout: 20_000}).toContain("ledgeline-report:begin");
    const first = readFileSync(report, "utf8");
    // Inside the 10-minute window, another change is not written now.
    appendFileSync(join(LIVE_COPY, "money.journal"), "\n2026-12-02 groceries\n    expenses:food      $1.00\n    assets:checking\n");
    await new Promise((resolve) => setTimeout(resolve, 3_000));
    expect(readFileSync(report, "utf8")).toBe(first);
});
