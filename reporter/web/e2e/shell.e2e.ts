// The shell (plan 58 A): the top bar and its tabs, the Reports bar and its
// breadcrumb, Browse, the Problems drawer, Settings → Accounts, and MBR's
// chrome gone from report pages. Over the `shell` fixture on 5188 (invented
// books: two standalone journals, a report with neither, a deep folder),
// which nothing here writes. Keyboard first: every flow but the breadcrumb
// click is keys only.
import {expect, test, type Page} from "@playwright/test";
import {SHELL_SERVER_URL} from "../playwright.config";
import {blocksRendered, openApp, reportFrame} from "./helpers";

const DEEP = "reports/archive/2025/quarterly-closing/a-very-long-folder-name-that-would-spill-into-the-page/old-quarter.md";

async function chord(page: Page, ...keys: string[]): Promise<void> {
    for (const key of keys) await page.keyboard.press(key);
}

test("the top bar: logo and name, two tabs, problems, settings and the folder; no sidebar", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL);
    const bar = page.getByTestId("top-bar");
    await expect(bar).toContainText("Reporter");
    await expect(page.getByTestId("tab-reports")).toHaveAttribute("aria-current", "page");
    await expect(page.getByTestId("tab-metrics")).not.toHaveAttribute("aria-current", "page");
    await expect(bar.locator('[data-action="problems"]')).toBeVisible();
    await expect(bar.locator('[data-action="settings"]')).toBeVisible();
    await expect(page.getByTestId("folder-name")).toHaveText("e2e-reporter-shell");
    // Gone: the sidebar, its report list and Open in Ledgeline (U12).
    await expect(page.getByTestId("report-tree")).toHaveCount(0);
    await expect(page.locator('[data-action="open-in-ledgeline"]')).toHaveCount(0);
    // The Reports bar, with nothing open yet.
    await expect(page.getByTestId("reports-bar")).toBeVisible();
    await expect(page.getByTestId("no-report")).toBeVisible();
});

test("g m and g r switch tabs, each with its own URL and options bar", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await expect(page.getByTestId("report-title")).toHaveText("Spending");
    await chord(page, "g", "m");
    await expect(page).toHaveURL(/[?&]tab=metrics/);
    await expect(page.getByTestId("tab-metrics")).toHaveAttribute("aria-current", "page");
    await expect(page.getByTestId("metrics-bar")).toBeVisible();
    await expect(page.getByTestId("reports-bar")).toHaveCount(0);
    // Metrics focuses its filter (plan 58 C); Escape hands the keys back.
    await expect(page.getByTestId("metrics-filter")).toBeFocused();
    await page.keyboard.press("Escape");
    // Back to Reports: the report that was open.
    await chord(page, "g", "r");
    await expect(page).toHaveURL(/report=reports%2Fok\.md/);
    await expect(page.getByTestId("report-title")).toHaveText("Spending");
    // Browser Back works between them.
    await page.goBack();
    await expect(page.getByTestId("metrics-bar")).toBeVisible();
});

test("Browse filters as you type and opens a report, all by keys", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL);
    await page.keyboard.press("b");
    const drawer = page.getByTestId("browse-drawer");
    await expect(drawer).toBeVisible();
    await expect(page.getByTestId("browse-filter")).toBeFocused();
    // Reports only: every report in the folder, no journals.
    await expect(drawer.getByRole("option")).toHaveCount(5);
    await expect(page.getByTestId("browse-list")).not.toContainText("journal");
    await page.keyboard.type("old quarter");
    await expect(drawer.getByRole("option")).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expect(drawer).toBeHidden();
    await expect(page).toHaveURL(new RegExp(`report=${encodeURIComponent(DEEP).replace(/\./g, "\\.")}`));
    await expect(page.getByTestId("report-title")).toHaveText("Old quarter");
    // Escape closes it without opening anything.
    await page.keyboard.press("b");
    await expect(drawer).toBeVisible();
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Escape");
    await expect(drawer).toBeHidden();
    await expect(page.getByTestId("report-title")).toHaveText("Old quarter");
});

test("deep folders fit: the drawer and the breadcrumb never spill into the page (D7)", async ({page}) => {
    await page.setViewportSize({width: 900, height: 700});
    await openApp(page, SHELL_SERVER_URL, DEEP);
    await expect(page.getByTestId("report-title")).toHaveText("Old quarter");
    // The breadcrumb folds the middle folders and stays on the bar.
    const crumbs = page.getByTestId("breadcrumb");
    await expect(crumbs.getByRole("button", {name: "…"})).toHaveCount(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);

    await page.keyboard.press("b");
    const drawer = page.getByTestId("browse-drawer");
    await expect(drawer).toBeVisible();
    // The deep folder is shown by its last segments, the whole path in its tooltip.
    const heading = drawer.locator("li[title]").filter({hasText: "…/"});
    await expect(heading).toHaveCount(1);
    await expect(heading).toHaveAttribute("title", DEEP.split("/").slice(0, -1).join("/"));
    const list = page.getByTestId("browse-list");
    expect(await list.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    const box = await drawer.locator("aside").boundingBox();
    expect(box?.width ?? 9999).toBeLessThanOrEqual(900 * 0.85 + 1);
});

test("a folder crumb opens Browse on that folder; Backspace widens it again", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await page.getByTestId("breadcrumb").getByRole("button", {name: "reports"}).click();
    const drawer = page.getByTestId("browse-drawer");
    await expect(drawer).toBeVisible();
    await expect(page.getByTestId("browse-folder")).toHaveText("reports");
    await expect(drawer.getByRole("option")).toHaveCount(5);
    await expect(page.getByTestId("browse-filter")).toBeFocused();
    await page.keyboard.press("Backspace");
    await expect(page.getByTestId("browse-folder")).toHaveCount(0);
    // Nothing navigated inside the report page.
    await page.keyboard.press("Escape");
    await expect(page).toHaveURL(/report=reports%2Fok\.md/);
});

test("a report without a journal says so in one line; Problems has the rest (D8)", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/lost.md");
    const note = page.getByTestId("no-journal");
    await expect(note).toBeVisible();
    await expect(note).toContainText("This report has no journal");
    // Not a wall naming every journal in the folder.
    await expect(note).not.toContainText("side.journal");
    await expect(page.getByTestId("problems-count")).toBeVisible();

    await chord(page, "g", "p");
    const drawer = page.getByTestId("problems-drawer");
    await expect(drawer).toBeVisible();
    const problem = drawer.getByTestId("problem").filter({hasText: "This report has no journal"});
    await expect(problem).toHaveCount(1);
    await expect(problem).toHaveAttribute("data-severity", "warning");
    // Not the list of every journal in the folder; the fix is a button.
    await expect(problem).not.toContainText("side.journal");
    await expect(problem.getByRole("button", {name: "Choose…"})).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(drawer).toBeHidden();

    // Another report: its problems replace these.
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await expect(page.getByTestId("no-journal")).toHaveCount(0);
    await chord(page, "g", "p");
    await expect(page.getByTestId("problems-drawer").getByTestId("problem").filter({hasText: "This report has no journal"})).toHaveCount(0);
});

test("Settings → Accounts opens on the folder's journal, not the last report's (D5)", async ({page}) => {
    // The last report read side.journal.
    await openApp(page, SHELL_SERVER_URL, "reports/side.md");
    await expect(page.getByTestId("report-title")).toHaveText("Side money");
    await chord(page, "g", "a");
    await expect(page.getByTestId("settings")).toBeVisible();
    await expect(page.getByTestId("settings-tab-accounts")).toHaveAttribute("aria-current", "page");
    const chooser = page.getByTestId("accounts-journal");
    // Two standalone journals and no `[reporter] journal`: the first.
    await expect(chooser).toHaveValue("money.journal");
    await expect(page.getByTestId("accounts-editor")).toContainText("expenses:rent");
    // The other journal is a choice.
    await chooser.selectOption("side.journal");
    await expect(page.getByTestId("accounts-editor")).toContainText("expenses:fun");
    // Done goes back where Settings was opened from.
    await page.getByTestId("settings-done").click();
    await expect(page).toHaveURL(/report=reports%2Fside\.md/);
});

test("keyboard only: help lists the shell's keys, the palette opens Settings, Escape closes it", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await page.keyboard.press("?");
    const help = page.getByTestId("key-help");
    await expect(help).toBeVisible();
    for (const label of ["Browse reports", "Show problems", "Go to Metrics", "Go to Reports", "Go to Settings → Accounts", "Settings"]) {
        await expect(help).toContainText(label);
    }
    await page.keyboard.press("Escape");
    await expect(help).toBeHidden();
    await page.keyboard.press("ControlOrMeta+Shift+P");
    await page.keyboard.type("settings");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("settings")).toBeVisible();
    await expect(page.getByTestId("settings-tab-general")).toHaveAttribute("aria-current", "page");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("settings")).toHaveCount(0);
    await expect(page).toHaveURL(/report=reports%2Fok\.md/);
});

test("report pages carry no MBR chrome, and a dashboard takes the whole width (U6, U7)", async ({page}) => {
    await page.setViewportSize({width: 1800, height: 900});
    await openApp(page, SHELL_SERVER_URL, "reports/wide.md");
    await blocksRendered(page);
    const frame = reportFrame(page);
    await expect(frame.locator("mbr-browse, mbr-search, mbr-info, mbr-nav, mbr-fuzzy-nav, nav.breadcrumbs, body > header, body > footer")).toHaveCount(0);
    const frameBox = await page.getByTestId("report-frame").boundingBox();
    const main = await frame.locator("main.lr-page").boundingBox();
    expect(frameBox).not.toBeNull();
    expect(main).not.toBeNull();
    // Pico caps a container at 1450px; a dashboard isn't capped.
    expect(main!.width).toBeGreaterThan(frameBox!.width - 100);
    expect(main!.width).toBeGreaterThan(1500);
});

test("Slides play at once and Escape leaves them (U8)", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await blocksRendered(page);
    const pressed = page.locator('[data-action^="view-"][aria-pressed="true"]');
    await expect(pressed).toHaveAttribute("data-action", "view-document");
    // document → slides (dashboard, document, slides)
    await page.keyboard.press("v");
    await expect(pressed).toHaveAttribute("data-action", "view-slides");
    // The deck is playing, on its first slide, with no Play button to press.
    await expect(reportFrame(page).locator(".reveal.ready, .reveal-viewport").first()).toBeAttached({timeout: 15_000});
    await expect(page.getByTestId("report-frame")).toHaveAttribute("src", /#\/0$/);
    await page.keyboard.press("Escape");
    await expect(pressed).toHaveAttribute("data-action", "view-document");
    await expect(page.getByTestId("report-frame")).not.toHaveAttribute("src", /#\//);
});

test("mod+. hides the bars and the + button; the corner chevron brings them back", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await blocksRendered(page);
    await page.keyboard.press("ControlOrMeta+.");
    await expect(page.getByTestId("top-bar")).toBeHidden();
    await expect(page.getByTestId("reports-bar")).toBeHidden();
    await expect(page.locator('[data-action="quick-log"]')).toBeHidden();
    const show = page.getByRole("button", {name: "Show the bars"});
    await expect(show).toBeVisible();
    await show.click();
    await expect(page.getByTestId("top-bar")).toBeVisible();
    await expect(page.getByTestId("reports-bar")).toBeVisible();
    // The top bar's own button hides them again; so does the key, on Metrics too.
    await page.getByTestId("top-bar").locator('[data-action="toggle-chrome"]').click();
    await expect(page.getByTestId("top-bar")).toBeHidden();
    await page.keyboard.press("ControlOrMeta+.");
    await expect(page.getByTestId("top-bar")).toBeVisible();
});

test("key hints: the view buttons say v cycles them, the Blocks menu shows its keys", async ({page}) => {
    await openApp(page, SHELL_SERVER_URL, "reports/ok.md");
    await expect(page.locator('[data-action="view-dashboard"]')).toHaveAttribute("title", "Show as a dashboard (v cycles the views)");
    await expect(page.getByTestId("view-key-hint")).toHaveText("v");
    await page.locator('[data-action="blocks-menu"]').click();
    const menu = page.getByTestId("blocks-menu");
    await expect(menu.locator('[data-action="new-block"] kbd')).toHaveText("n");
    await expect(menu.locator('[data-action="edit-source"] kbd')).toHaveText(/E/);
});
