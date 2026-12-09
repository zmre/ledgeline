// An external journal edit updates the block in place (plan 57 §4.2, §14
// phase 4 "done when"): the widget re-renders on the SSE `changed` event
// without reloading the page.
import {appendFileSync} from "node:fs";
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
