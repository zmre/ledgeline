// How much of the transaction list a laptop shows with Insights open.
//
// The open panel once took most of a laptop's window. It is now short enough to
// leave transactions under it as the page opens, and the list has a window's
// height of its own that the page scrolls to. These check the rows on screen at
// rest and once scrolled to, that the cursor stays there through moves and
// window resizes, that the panel's controls answer from its title row, and that
// a closed panel still leaves a page that fits the window.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const FIXED_NOW = new Date(2026, 6, 8, 12, 0, 0); // local 2026-07-08, as smoke.e2e.ts

/** Whole transactions on screen once the page has scrolled to the list. */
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

/** Transactions wholly on screen, posting lines and all: in the window, under the page's header and the table's own. */
const rowsOnScreen = (page: Page): Promise<number> =>
    page.evaluate(() => {
        const list = document.querySelector("tbody")?.closest("div")?.getBoundingClientRect();
        const head = document.querySelector("thead")?.getBoundingClientRect();
        if (list === undefined || head === undefined) return -1;
        const bottom = Math.min(window.innerHeight, list.bottom);
        const bands: {top: number; bottom: number}[] = [];
        for (const row of document.querySelectorAll("tbody tr:not([aria-hidden])")) {
            const box = row.getBoundingClientRect();
            const last = bands.at(-1);
            if (row.hasAttribute("data-txn")) bands.push({top: box.top, bottom: box.bottom});
            else if (last !== undefined) last.bottom = Math.max(last.bottom, box.bottom);
        }
        return bands.filter((band) => band.top >= head.bottom - 1 && band.bottom <= bottom + 1).length;
    });

/** How far the page can scroll. */
const pageOverflow = (page: Page): Promise<number> => page.evaluate(() => document.documentElement.scrollHeight - window.innerHeight);

const cursored = (page: Page) => page.locator("tbody tr[aria-current='true']");

for (const {atRest, ...size} of [
    {width: 1200, height: 800, atRest: 5},
    {width: 1440, height: 900, atRest: 7},
]) {
    for (const insightsTab of ["activity", "balances"]) {
        test(`journal height: ${insightsTab} open at ${size.width}x${size.height} leaves a full list`, async ({page}) => {
            await openJournal(page, size, {insightsOpen: true, insightsTab});

            // As it opens, before any key or scroll, with the chart drawn.
            await expect(
                page
                    .getByTestId(insightsTab === "activity" ? "insights-pie" : "balances-pie")
                    .locator("path")
                    .first()
            ).toBeVisible();
            await expect.poll(() => rowsOnScreen(page)).toBeGreaterThanOrEqual(atRest);
            expect(await page.evaluate(() => window.scrollY)).toBe(0);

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

test("journal height: the panel's controls answer from its title row, and the title still closes it", async ({page}) => {
    await openJournal(page, {width: 1200, height: 800}, {insightsOpen: true});
    const controls = page.getByTestId("insights-controls");

    // A real pointer: the title's checkbox covers the whole row.
    await controls.getByRole("tab", {name: "Balances"}).click();
    await expect(page.getByTestId("balances-view")).toBeVisible();
    await controls.getByRole("tab", {name: "Activity"}).click();
    await controls.getByRole("button", {name: "Line"}).click();
    await expect(page.getByTestId("insights-line")).toBeVisible();

    // The legend shows one account alone, and brings the rest back.
    const lines = page.getByTestId("insights-line").locator("path.lc-path");
    const drawn = await lines.count();
    const entry = page.getByTestId("insights-legend").getByRole("button").first();
    await entry.click();
    await expect(entry).toHaveAttribute("aria-pressed", "true");
    await expect.poll(() => lines.count()).toBeLessThan(drawn);
    await entry.click();
    await expect(lines).toHaveCount(drawn);

    // Between and beside the controls the row is still the toggle.
    const heading = page.getByRole("heading", {name: "Insights"});
    const box = await heading.boundingBox();
    if (box === null) throw new Error("no heading");
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect(page.getByTestId("insights-legend")).toHaveCount(0);
    await expect(controls).toHaveCount(0);
    await expect(heading).toBeVisible();
});

test("journal height: the wheel moves the page to the list, then the list", async ({page}) => {
    await openJournal(page, {width: 1440, height: 900}, {insightsOpen: true});
    const scrolls = () =>
        page.evaluate(() => ({page: Math.round(window.scrollY), list: Math.round(document.querySelector("tbody")?.closest("div")?.scrollTop ?? -1)}));

    // Over the list, whose top is still below the panel.
    await page.mouse.move(700, 700);
    await page.mouse.wheel(0, 100);
    await expect.poll(scrolls).toEqual({page: 100, list: 0});

    await page.mouse.wheel(0, 5000);
    const end = await pageOverflow(page);
    await expect.poll(async () => (await scrolls()).page).toBe(end);
    await expect.poll(() => rowsOnScreen(page)).toBeGreaterThanOrEqual(MIN_ROWS);
    const settled = await scrolls();

    await page.mouse.move(700, 500);
    await page.mouse.wheel(0, 400);
    await expect.poll(async () => (await scrolls()).list).toBeGreaterThan(0);
    expect((await scrolls()).page).toBe(settled.page);
});
