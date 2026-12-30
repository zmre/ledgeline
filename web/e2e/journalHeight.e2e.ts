// How much of the transaction list a laptop shows with Insights open.
//
// The page used to be exactly one window tall, so the open panel left the list
// about two rows. The list now has a window's height of its own and the page
// scrolls to it: these check the rows on screen, that the cursor stays there
// through moves and window resizes, and that a closed panel still leaves a page
// that fits the window.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08, as smoke.e2e.ts

const MIN_ROWS = 8;

async function openJournal(page: Page, size: {width: number; height: number}, prefs: Record<string, unknown>): Promise<void> {
    await page.setViewportSize(size);
    await page.clock.setFixedTime(FIXED_NOW);
    await page.addInitScript(
        ([url, token, extra]) => {
            localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token, ...extra}));
        },
        [API_URL, API_TOKEN, prefs] as const
    );
    await page.goto("/?preset=all");
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
}

/** Transactions whose row is wholly on screen: in the window, under the page's header and the table's own. */
const rowsOnScreen = (page: Page): Promise<number> =>
    page.evaluate(() => {
        const list = document.querySelector("tbody")?.closest("div")?.getBoundingClientRect();
        const head = document.querySelector("thead")?.getBoundingClientRect();
        if (list === undefined || head === undefined) return -1;
        const bottom = Math.min(window.innerHeight, list.bottom);
        return [...document.querySelectorAll("tbody tr[data-txn]")].filter((row) => {
            const box = row.getBoundingClientRect();
            return box.top >= head.bottom - 1 && box.bottom <= bottom + 1;
        }).length;
    });

/** How far the page can scroll. */
const pageOverflow = (page: Page): Promise<number> => page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight);

const cursored = (page: Page) => page.locator("tbody tr[aria-current='true']");

for (const size of [
    {width: 1200, height: 800},
    {width: 1440, height: 900},
]) {
    for (const insightsTab of ["activity", "balances"]) {
        test(`journal height: ${insightsTab} open at ${size.width}x${size.height} leaves a full list`, async ({page}) => {
            await openJournal(page, size, {insightsOpen: true, insightsTab});

            // To the end and back: the page brings the whole list into view.
            await page.keyboard.press("Shift+G");
            await expect(cursored(page)).toBeInViewport({ratio: 1});
            await page.keyboard.press("g");
            await page.keyboard.press("g");
            await expect(cursored(page)).toBeInViewport({ratio: 1});
            await expect.poll(() => rowsOnScreen(page)).toBeGreaterThanOrEqual(MIN_ROWS);

            // Far enough down that a shorter window would cut the cursor off.
            for (let i = 0; i < 9; i += 1) await page.keyboard.press("j");
            for (const height of [size.height - 250, size.height + 200, size.height]) {
                await page.setViewportSize({width: size.width, height});
                await expect(cursored(page)).toBeInViewport({ratio: 1});
            }
            await expect.poll(() => rowsOnScreen(page)).toBeGreaterThanOrEqual(MIN_ROWS);
        });
    }

    test(`journal height: with Insights closed the page fits ${size.width}x${size.height}`, async ({page}) => {
        await openJournal(page, size, {insightsOpen: false});

        await expect.poll(() => pageOverflow(page)).toBe(0);
        await expect(page.locator("footer")).toBeInViewport({ratio: 1});
        await page.setViewportSize({width: size.width, height: size.height - 150});
        await expect.poll(() => pageOverflow(page)).toBe(0);
    });
}

test("journal height: the wheel moves the page to the list, then the list", async ({page}) => {
    await openJournal(page, {width: 1440, height: 900}, {insightsOpen: true});
    const scrolls = () =>
        page.evaluate(() => ({page: Math.round(window.scrollY), list: Math.round(document.querySelector("tbody")?.closest("div")?.scrollTop ?? -1)}));

    // Over the strip of list at the window's bottom edge.
    await page.mouse.move(700, 880);
    await page.mouse.wheel(0, 300);
    await expect.poll(scrolls).toEqual({page: 300, list: 0});

    await page.mouse.wheel(0, 5000);
    await expect.poll(() => rowsOnScreen(page)).toBeGreaterThanOrEqual(MIN_ROWS);
    const settled = await scrolls();

    await page.mouse.move(700, 500);
    await page.mouse.wheel(0, 400);
    await expect.poll(async () => (await scrolls()).list).toBeGreaterThan(0);
    expect((await scrolls()).page).toBe(settled.page);
});
