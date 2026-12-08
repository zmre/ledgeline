// Open a report and see its blocks rendered by the widget (plan 57 §15).
import {expect, test} from "@playwright/test";
import {API_TOKEN, SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

test("the folder's reports are listed and a report's blocks render", async ({page}) => {
    await openApp(page, SERVER_URL);
    await expect(page.getByTestId("report-tree").getByRole("link", {name: "Health"})).toBeVisible();
    await page.getByTestId("report-tree").getByRole("link", {name: "Health"}).click();
    await expect(page.getByTestId("report-title")).toHaveText("Health");
    await blocksRendered(page);
    const frame = reportFrame(page);
    // Five blocks: charts carry marks, the print block is a table.
    await expect(frame.locator(".lr-block")).toHaveCount(5);
    await expect(frame.locator(".lr-block svg g.mark").first()).toBeAttached();
    await expect(frame.locator(".lr-block table").first()).toBeAttached();
    // The fences are gone: no raw query shows, and no snapshot leaked in.
    await expect(frame.locator('pre[data-mbr-claimed="ledgeline-report"]')).toHaveCount(0);
    await expect(frame.locator(".lr-error")).toHaveCount(0);
});

test("a chart's marks are reachable by arrow keys and announce their value", async ({page}) => {
    await openApp(page, SERVER_URL, "reports/health.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    const svg = frame.locator(".lr-block svg").first();
    await svg.focus();
    await page.keyboard.press("ArrowRight");
    const focused = frame.locator("g.mark:focus");
    await expect(focused).toHaveAttribute("aria-label", /.+/);
    await expect(frame.locator(".lr-tooltip")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("expand-sheet")).toBeVisible();
    await expect(page.getByTestId("expand-mark")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("expand-sheet")).toBeHidden();
});

test("report pages are gated and carry the report CSP", async ({request}) => {
    const widget = await request.get(`${SERVER_URL}/.ledgeline-reporter/widget.js`);
    expect(widget.ok()).toBe(true);
    // Without the token or the session cookie, no page.
    expect((await request.get(`${SERVER_URL}/reports/health/`)).status()).toBe(401);
    const page = await request.get(`${SERVER_URL}/reports/health/`, {headers: {Authorization: `Bearer ${API_TOKEN}`}});
    expect(page.ok()).toBe(true);
    const csp = page.headers()["content-security-policy"] ?? "";
    expect(csp).toContain("/.ledgeline-reporter/");
    expect(csp).toContain("frame-ancestors 'self'");
    expect(csp).not.toContain("'unsafe-eval'");
    expect(await page.text()).toContain("/.ledgeline-reporter/widget.js");
});
