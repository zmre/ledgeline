// The Track area and the Accounts area (plan 57 §6, §6.1, §7.1), over the
// server on 5184 and its scratch copy of the `track` fixture. The tests run
// in order and build on each other's writes; the clock is pinned to Monday
// 2026-12-07 so "today", "this week" and the dots are fixed.
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN, TRACK_COPY, TRACK_SERVER_URL} from "../playwright.config";

test.describe.configure({mode: "serial"});

const TODAY = "2026-12-07T10:00:00";

function books(file: string): string {
    return readFileSync(join(import.meta.dirname, "..", TRACK_COPY, file), "utf8");
}

// MERGE SEAM (A): Track is the Metrics tab of the root route (plan 58 U1).
async function openTrack(page: Page, query = ""): Promise<void> {
    await page.clock.setFixedTime(new Date(TODAY));
    await page.goto(`${TRACK_SERVER_URL}/app/?tab=metrics${query.replace(/^\?/, "&")}#token=${API_TOKEN}`);
    await expect(page.getByTestId("track-today").or(page.getByTestId("tracker-detail"))).toBeVisible();
    // Track's keys wait for the folder: the top bar names it once it has loaded.
    await expect(page.getByTestId("folder-name")).not.toHaveText("No folder");
}

function card(page: Page, account: string) {
    return page.locator(`[data-testid="tracker-card"][data-account="${account}"]`);
}

test("Today lists the trackers; 3 then space checks off the floss", async ({page}) => {
    await openTrack(page);
    await expect(page.getByTestId("tracker-card")).toHaveCount(4);
    await expect(page.getByTestId("track-date")).toHaveText("2026-12-07");
    const floss = card(page, "habits:floss");
    await expect(floss.getByTestId("tracker-summary")).toHaveText("not yet today");

    await page.keyboard.press("3");
    await expect(floss).toBeFocused();
    await page.keyboard.press(" ");

    await expect(floss.getByTestId("tracker-summary")).toHaveText("done today");
    await expect(floss.locator('[data-testid="tracker-dots"] li').last()).toHaveAttribute("data-done", "true");
    expect(books("log.journal")).toMatch(/2026-12-07\n {4}\(habits:floss\) {2}1/);
});

test("a number logs with Enter, and mod+z takes it out again", async ({page}) => {
    await openTrack(page);
    const run = card(page, "fitness:run");
    await expect(run.getByTestId("tracker-summary")).toHaveText("0 / 20 mi this week");

    await page.keyboard.press("2");
    await page.keyboard.press("Enter");
    const field = run.getByTestId("tracker-value");
    await expect(field).toBeFocused();
    await field.fill("3.1");
    await field.press("Enter");

    await expect(run.getByTestId("tracker-summary")).toHaveText("3.1 / 20 mi this week");
    expect(books("log.journal")).toContain("(fitness:run)  3.1 mi");

    // Out of the field (shortcuts are off while typing), then undo.
    await field.press("Escape");
    await page.keyboard.press("ControlOrMeta+z");
    await expect(run.getByTestId("tracker-summary")).toHaveText("0 / 20 mi this week");
    expect(books("log.journal")).not.toContain("3.1 mi");
});

test("y logs for yesterday", async ({page}) => {
    await openTrack(page);
    await page.keyboard.press("y");
    await expect(page.getByTestId("track-date")).toHaveText("2026-12-06");
    await page.keyboard.press("t");
    await expect(page.getByTestId("track-date")).toHaveText("2026-12-07");
});

test("quick log refuses a unit that isn't the tracker's, then logs", async ({page}) => {
    await openTrack(page);
    await page.keyboard.press("l");
    const box = page.getByTestId("quick-log");
    await expect(box).toBeVisible();
    const input = box.getByTestId("quick-log-input");
    await expect(input).toBeFocused();

    await input.fill("run 12 km");
    await expect(box.getByTestId("quick-log-error")).toContainText("mi");

    await input.fill("2.5 run type:trail ; hill loop");
    await expect(box.getByTestId("quick-log-preview")).toContainText("fitness:run");
    await expect(box.getByTestId("quick-log-preview")).toContainText("2.5 mi on 2026-12-07");
    await input.press("Enter");

    await expect(box).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("Logged");
    await expect(card(page, "fitness:run").getByTestId("tracker-summary")).toHaveText("2.5 / 20 mi this week");
    expect(books("log.journal")).toMatch(/2026-12-07 hill loop\n {4}\(fitness:run\) {2}2\.5 mi {2}; type:trail/);
});

test("a second goal period is written, with the stacking warning", async ({page}) => {
    await openTrack(page);
    await page.keyboard.press("2");
    await page.keyboard.press("o");
    const detail = page.getByTestId("tracker-detail");
    await expect(detail).toBeVisible();
    await expect(detail.getByTestId("goal")).toHaveCount(1);

    await page.keyboard.press("G");
    await expect(detail.getByTestId("goal-amount")).toBeFocused();
    await detail.getByTestId("goal-period").selectOption("monthly");
    await detail.getByTestId("goal-amount").fill("80");
    await detail.getByTestId("goal-amount").press("Enter");

    await expect(detail.getByTestId("goal-warning")).toContainText("hledger adds them");
    await expect(detail.getByTestId("goal")).toHaveCount(2);
    expect(books("main.journal")).toMatch(/~ monthly\n {4}\(fitness:run\) {2}80 mi/);

    // Escape goes back to Today, where the card says the goals stack.
    await detail.getByTestId("goal-amount").blur();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("track-today")).toBeVisible();
    await expect(card(page, "fitness:run")).toContainText("goals stack");
});

test("a new tracker in an undeclared unit asks to add its commodity", async ({page}) => {
    await openTrack(page);
    await page.keyboard.press("N");
    const dialog = page.getByTestId("new-tracker");
    await expect(dialog).toBeVisible();
    await dialog.getByTestId("new-tracker-account").fill("fitness:bike");
    await dialog.getByTestId("new-tracker-kind-sum").check();
    await dialog.getByTestId("new-tracker-unit").fill("km");
    await dialog.getByTestId("new-tracker-goal").fill("50");
    await dialog.getByTestId("new-tracker-save").click();

    const prompt = page.getByTestId("commodity-prompt");
    await expect(prompt).toContainText("commodity km");
    expect(books("main.journal")).toContain("account fitness:bike  ; track:sum, unit:km");
    await expect(prompt.getByTestId("commodity-add")).toBeFocused();
    await page.keyboard.press("Enter");

    await expect(prompt).toBeHidden();
    await expect.poll(() => books("main.journal")).toContain("commodity 1.0 km");
    await expect(card(page, "fitness:bike")).toBeVisible();
    await expect(card(page, "fitness:bike").getByTestId("tracker-summary")).toHaveText("0 / 50 km this week");
});

test("Save as report writes a new report and opens it", async ({page}) => {
    await openTrack(page, "?tracker=fitness%3Arun&journal=main.journal&interval=M");
    await expect(page.getByTestId("detail-block").first()).toBeVisible();
    await page.keyboard.press("S");
    const dialog = page.getByTestId("save-report");
    await expect(dialog.getByTestId("save-report-folder")).toHaveValue("reports");
    await expect(dialog.getByTestId("save-report-name")).toHaveValue("fitness-run");
    await dialog.getByTestId("save-report-name").press("Enter");

    await expect(page).toHaveURL(/report=reports%2Ffitness-run\.md/);
    expect(books("reports/fitness-run.md")).toContain("type: report");
});

test("g a opens Settings → Accounts, and a tag saves to the journal", async ({page}) => {
    await openTrack(page);
    await page.keyboard.press("g");
    await page.keyboard.press("a");
    // MERGE SEAM (A): Accounts is a Settings section (plan 58 U2), on the folder's journal.
    await expect(page.getByTestId("settings")).toBeVisible();
    await expect(page.getByTestId("accounts-area")).toBeVisible();
    await expect(page.getByTestId("accounts-journal")).toHaveValue("main.journal");
    const editor = page.getByTestId("accounts-editor");
    await expect(editor).toBeVisible();

    await page.locator('[data-testid="accounts-row"][data-account="expenses:coffee"]').getByTestId("accounts-row-open").click();
    const sheet = page.getByTestId("accounts-sheet");
    // Reporter always shows Tracking.
    await expect(sheet.getByTestId("accounts-tab-tracking")).toBeVisible();
    await sheet.getByTestId("accounts-tab-advanced").click();
    await sheet.getByTestId("accounts-add-tag").click();
    await sheet.getByTestId("accounts-tag-name").last().fill("kpi");
    await sheet.getByTestId("accounts-tag-value").last().fill("treat");
    await sheet.getByTestId("accounts-save").click();

    await expect(sheet.getByTestId("accounts-saved")).toBeVisible();
    expect(books("main.journal")).toMatch(/account expenses:coffee +; type: X, kpi: treat/);
});
