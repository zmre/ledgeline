// Phone widths (plan 51 phase 4, PLAN J12): at an iPhone 15 Pro's 393 px, in
// the iOS app's native mode, at the UI scales its pinch steps to, no page
// scrolls sideways. What genuinely needs width (the lists, the bill table,
// the books' postings) scrolls in its own box; the invoice is shown whole,
// as tall as its page, and a page that can't get that narrow (a fixed-width
// sheet) is scaled down to fit rather than spilling.
//
// Same harness as invoices.e2e.ts: `--server` on :5199 over a scratch copy of
// invoicer/fixtures/accrual, the SPA's `vite preview` on :4273. It only
// reads, so it runs in the "pages" project.

import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const FIXED_NOW = new Date(2026, 10, 17, 12, 0, 0);
const PHONE = {width: 393, height: 852};

/** Every main screen, by path under /app. 104 is paid (the books list its payment), 108 a draft. */
const ROUTES = [
    "/app/",
    "/app/invoices",
    "/app/invoices/104",
    "/app/invoices/105",
    "/app/invoices/108",
    "/app/invoices/108/edit",
    "/app/new",
    "/app/customers",
    "/app/customers/customers/Customer%20X",
    "/app/customers/customers/Fred%20Smith",
    "/app/customers/new",
    "/app/catalog",
    "/app/snippets",
    "/app/templates",
    "/app/templates/invoices/tpl/myco-default",
    "/app/to-bill",
    "/app/time",
    "/app/settings?tab=books",
    "/app/settings?tab=appearance",
];

/**
 * Open the app as the iOS app shows it: the native markers set before any
 * script runs (packages/ui native/detect.ts), and the saved UI scale answered
 * as `scale` (this server keeps prefs in the browser, so the GET is answered
 * here, as dashboard.e2e.ts answers the theme).
 */
async function phone(page: Page, scale: number): Promise<void> {
    await page.clock.setFixedTime(FIXED_NOW);
    await page.setViewportSize(PHONE);
    await page.addInitScript(() => {
        (window as unknown as {__LEDGELINE_NATIVE__: unknown}).__LEDGELINE_NATIVE__ = {platform: "ios", idiom: "phone", version: 1};
        document.documentElement.classList.add("ll-native");
    });
    await page.route("**/api/ui-prefs", async (route) => {
        if (route.request().method() !== "GET") return route.continue();
        const response = await route.fetch();
        const body = (await response.json()) as {prefs?: Record<string, unknown>};
        await route.fulfill({response, json: {...body, prefs: {...body.prefs, uiScale: scale}}});
    });
}

async function visit(page: Page, path: string): Promise<void> {
    await page.goto(`${path}#token=${API_TOKEN}`);
    await expect(page.locator("main")).toBeVisible();
    // The page's data and fonts in, and any frame's page measured.
    await page.waitForLoadState("load");
    await page.waitForTimeout(500);
}

/** How far the page, and <main> (the scroller in native mode), scroll sideways: 0 when they don't. */
async function sideways(page: Page): Promise<{page: number; main: number}> {
    return page.evaluate(() => {
        const root = document.scrollingElement ?? document.documentElement;
        const main = document.querySelector("main");
        return {page: root.scrollWidth - root.clientWidth, main: main === null ? 0 : main.scrollWidth - main.clientWidth};
    });
}

test.describe("phone widths (393 px, native mode)", () => {
    for (const scale of [100, 150, 200]) {
        test(`no page scrolls sideways at ${scale} %`, async ({page}) => {
            await phone(page, scale);
            for (const path of ROUTES) {
                await visit(page, path);
                await expect(page.locator("html")).toHaveCSS("font-size", `${(16 * scale) / 100}px`);
                expect(await sideways(page), `${path} at ${scale} %`).toEqual({page: 0, main: 0});
            }
        });
    }

    test("the invoice fits the width and never scrolls itself", async ({page}) => {
        await phone(page, 100);
        await visit(page, "/app/invoices/104");
        const paper = page.getByTestId("invoice-paper");
        await expect(paper).toBeVisible();
        const frame = page.getByTestId("invoice-frame");
        await expect(frame).toHaveAttribute("scrolling", "no");
        const box = await paper.boundingBox();
        expect(box!.x + box!.width).toBeLessThanOrEqual(PHONE.width);
        // As tall as its page: nothing inside the frame left to scroll to.
        const inner = await frame.evaluate((el) => {
            const doc = (el as HTMLIFrameElement).contentDocument!.documentElement;
            return {x: doc.scrollWidth - doc.clientWidth, y: doc.scrollHeight - doc.clientHeight};
        });
        expect(inner).toEqual({x: 0, y: 0});
        // The books' postings scroll in their own box, if at all.
        expect((await sideways(page)).main).toBe(0);
    });

    test("a page that can't get that narrow is scaled down whole, not spilled", async ({page}) => {
        await phone(page, 100);
        // The invoice's own page swapped for a fixed-width sheet: 8.5 × 11 in.
        await page.route("**/*", async (route) => {
            const request = route.request();
            if (request.resourceType() !== "document" || request.frame() === page.mainFrame()) return route.fallback();
            await route.fulfill({
                contentType: "text/html",
                body: '<!doctype html><html><body style="margin:0"><div style="width:816px;height:1056px;background:#eee">Sheet</div></body></html>',
            });
        });
        await visit(page, "/app/invoices/104");
        const paper = page.getByTestId("invoice-paper");
        await expect(paper).toHaveAttribute("data-scale", /^0\.\d+/);
        const scale = Number(await paper.getAttribute("data-scale"));
        const box = (await paper.boundingBox())!;
        expect(box.x + box.width).toBeLessThanOrEqual(PHONE.width);
        // The sheet is laid out at its own width and scaled to the box: its whole height shows.
        expect(scale).toBeCloseTo((box.width - 2) / 816, 2);
        expect(box.height).toBeGreaterThanOrEqual(1056 * scale);
        expect(box.height).toBeLessThan(1056 * scale + 4);
        expect(await sideways(page)).toEqual({page: 0, main: 0});
    });

    test("on a wide window the invoice is unscaled", async ({page}) => {
        await page.clock.setFixedTime(FIXED_NOW);
        await page.setViewportSize({width: 1280, height: 900});
        await visit(page, "/app/invoices/104");
        await expect(page.getByTestId("invoice-paper")).toHaveAttribute("data-scale", "1");
    });
});
