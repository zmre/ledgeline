// Below a container width, a dashboard stacks its sections in source order
// (plan 57 §4.2 Layout, MBR MD1).
import {expect, test} from "@playwright/test";
import {SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

test.use({viewport: {width: 480, height: 900}});

test("a narrow dashboard is one column", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    const sections = reportFrame(page).locator(".mbr-grid > section");
    const count = await sections.count();
    expect(count).toBeGreaterThan(1);
    const lefts = new Set<number>();
    for (let i = 0; i < count; i += 1) {
        const box = await sections.nth(i).boundingBox();
        if (box !== null) lefts.add(Math.round(box.x));
    }
    expect(lefts.size).toBe(1);
    // Nothing overflows sideways.
    const frameWidth = await reportFrame(page)
        .locator("html")
        .evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(frameWidth).toBeLessThanOrEqual(1);
});
