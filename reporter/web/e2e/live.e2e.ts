// An external journal edit updates the block in place: the widget
// re-renders on the SSE `changed` event without reloading the page. Every test
// that edits this copy is in this file: files run at the same time, and one's
// edit would set off the other's automatic snapshot.
import {appendFileSync, mkdirSync, readFileSync, writeFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test} from "@playwright/test";
import {LIVE_COPY, LIVE_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

test("appending a run updates the miles block without a page reload", async ({page}) => {
    await openApp(page, LIVE_SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const first = frame.locator(".lr-block").first();
    const before = (await first.locator(".lr-content").innerHTML()).trim();
    // Mark the frame's window: a reload would lose it.
    const handle = await page.locator('[data-testid="report-frame"]').elementHandle();
    const win = await handle!.contentFrame();
    await win!.evaluate(() => ((window as unknown as {__lrMarker: number}).__lrMarker = 42));

    appendFileSync(join(import.meta.dirname, "..", LIVE_COPY, "fitness.journal"), "\n2026-11-28 run  ; type:road\n    (fitness:run)       9.0 mi\n");

    await expect.poll(async () => (await first.locator(".lr-content").innerHTML()).trim(), {timeout: 15_000}).not.toBe(before);
    expect(await win!.evaluate(() => (window as unknown as {__lrMarker?: number}).__lrMarker)).toBe(42);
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

// The sanitiser between a template and the page refuses `var()` by itself, and
// the theme's colours are all written with it.
test("a template block is drawn in the theme's colour, and follows it", async ({page}) => {
    mkdirSync(join(LIVE_COPY, "blocks"), {recursive: true});
    writeFileSync(
        join(LIVE_COPY, "blocks/colour.html"),
        '<p class="lr-colour" style="color: {{ theme.chart[1] }}; font-weight: 700">{{ rows | length }}</p>\n'
    );
    writeFileSync(
        join(LIVE_COPY, "reports/template.md"),
        "---\ntype: report\ntitle: Template\njournal: ../all.journal\n---\n\n```ledgeline-report\nbal expenses -b 2026-09 -e 2026-12\n\nTemplate\n  file=/blocks/colour.html\n```\n"
    );
    await openApp(page, LIVE_SERVER_URL, "reports/template.md");
    await blocksRendered(page);
    const text = reportFrame(page).locator(".lr-colour");
    await expect(text).toBeVisible();
    await expect(text).toHaveCSS("font-weight", "700");
    await expect(text).toHaveAttribute("style", /^color:var\(--chart-2,#[0-9a-f]{6}\);/);
    // Set nearer than any theme's own value, so it is the one that counts.
    await text.evaluate((element) => element.parentElement!.style.setProperty("--chart-2", "rgb(1, 2, 3)"));
    await expect(text).toHaveCSS("color", "rgb(1, 2, 3)");
});
