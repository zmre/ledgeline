import {expect, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

/** Open the embedded SPA on `server` with the token, optionally on a report. */
export async function openApp(page: Page, server: string, report?: string): Promise<void> {
    const query = report === undefined ? "" : `?report=${encodeURIComponent(report)}`;
    await page.goto(`${server}/app/${query}#token=${API_TOKEN}`);
    await expect(page.getByTestId("report-tree")).toBeVisible();
}

/** The report frame. */
export function reportFrame(page: Page) {
    return page.frameLocator('[data-testid="report-frame"]');
}

/** Wait until the frame's widget has rendered every block (no busy block left). */
export async function blocksRendered(page: Page): Promise<void> {
    const frame = reportFrame(page);
    await expect(frame.locator(".lr-block").first()).toBeVisible();
    await expect(frame.locator('.lr-block[aria-busy="true"]')).toHaveCount(0, {timeout: 30_000});
}
