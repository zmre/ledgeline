import {expect, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

/**
 * Open the embedded SPA on `server` with the token, optionally on a report
 * (or on any query, `?tab=metrics`), and wait for the folder to load: the top
 * bar names it (plan 58 U1).
 */
export async function openApp(page: Page, server: string, report?: string, query?: string): Promise<void> {
    const search = query ?? (report === undefined ? "" : `?report=${encodeURIComponent(report)}`);
    await page.goto(`${server}/app/${search}#token=${API_TOKEN}`);
    await expect(page.getByTestId("top-bar")).toBeVisible();
    await expect(page.getByTestId("folder-name")).not.toHaveText("No folder");
}

/** Open the Browse drawer (`b`) and open the report titled `title` from it. */
export async function browseTo(page: Page, title: string): Promise<void> {
    await page.keyboard.press("b");
    const drawer = page.getByTestId("browse-drawer");
    await expect(drawer).toBeVisible();
    await drawer.getByRole("option").filter({hasText: title}).getByRole("button").click();
    await expect(drawer).toBeHidden();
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
