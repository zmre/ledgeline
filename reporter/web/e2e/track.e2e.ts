// The Track area (Metrics) and the Accounts area, over the server on
// 5184 and its scratch copy of the `track`
// fixture. The tests run in order and build on each other's writes; the
// clock is pinned to Monday 2026-12-07 so "today", "this week" and the dots
// are fixed. Keyboard only: Metrics opens with the filter focused, so
// `Escape` hands the keys to the cards first.
import {readFileSync, writeFileSync} from "node:fs";
import {join} from "node:path";
import {expect, test, type Page} from "@playwright/test";
import {API_TOKEN, TRACK_COPY, TRACK_SERVER_URL} from "../playwright.config";

test.describe.configure({mode: "serial"});

const TODAY = "2026-12-07T10:00:00";

function books(file: string): string {
    return readFileSync(join(import.meta.dirname, "..", TRACK_COPY, file), "utf8");
}

// Track is the Metrics tab of the root route.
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

/**
 * Leave the filter (focused when Metrics opens) for the cards, sorted by
 * name: by default the one logged last is first, which depends on what the
 * tests before logged.
 */
async function toCards(page: Page): Promise<void> {
    await expect(page.getByTestId("metrics-filter")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator('[data-testid="tracker-card"]:focus')).toHaveCount(1);
    const sort = page.getByTestId("metrics-sort");
    if ((await sort.inputValue()) === "recent") await page.keyboard.press("s");
    await expect(sort).toHaveValue("name");
}

/** How many times `needle` appears in `file` of the books. */
function count(file: string, needle: string): number {
    return books(file).split(needle).length - 1;
}

/** The quick logger's slot key on this platform (⌘⌥N on a Mac, Ctrl+Alt+N elsewhere). */
const slot = (digit: number): string => `ControlOrMeta+Alt+Digit${digit}`;
const PIN = "ControlOrMeta+Alt+KeyP";

test("Metrics lists the trackers; 3 then space checks off the floss", async ({page}) => {
    await openTrack(page);
    await expect(page.getByTestId("tracker-card")).toHaveCount(4);
    // The Today/Yesterday chips are gone: cards log for today.
    await expect(page.getByTestId("track-date")).toHaveCount(0);
    await toCards(page);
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

    await toCards(page);
    await page.keyboard.press("2");
    await expect(run).toBeFocused();
    // `i` types a value (`Enter` on a card opens its detail now).
    await page.keyboard.press("i");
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

test("the cards start with the one logged last, and stay put while logging", async ({page}) => {
    await openTrack(page);
    await expect(page.getByTestId("metrics-sort")).toHaveValue("recent");
    const accounts = () => page.getByTestId("tracker-card").evaluateAll((cards) => cards.map((c) => (c as HTMLElement).dataset.account));
    // The floss was checked off today; nothing else was logged this week.
    await expect.poll(async () => (await accounts())[0]).toBe("habits:floss");
    const before = await accounts();
    const run = card(page, "fitness:run");
    await run.getByTestId("tracker-value").fill("1");
    await run.getByTestId("tracker-value").press("Enter");
    await expect(run.getByTestId("tracker-summary")).toHaveText("1 / 20 mi this week");
    expect(await accounts()).toEqual(before);
    await page.keyboard.press("Escape");
    await page.keyboard.press("ControlOrMeta+z");
    await expect(run.getByTestId("tracker-summary")).toHaveText("0 / 20 mi this week");
});

test("quick log refuses a unit that isn't the tracker's, then logs", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    // Quick log moved from `l` (now "card to the right") to `q`.
    await page.keyboard.press("q");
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
    await toCards(page);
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

    // Escape goes back to Metrics, where the card says the goals stack.
    await detail.getByTestId("goal-amount").blur();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("track-today")).toBeVisible();
    await expect(card(page, "fitness:run")).toContainText("goals stack");
});

test("the filter narrows the cards, Enter opens the first match, Escape clears it", async ({page}) => {
    await openTrack(page);
    const filter = page.getByTestId("metrics-filter");
    await expect(filter).toBeFocused();

    await page.keyboard.type("flo");
    await expect(page.getByTestId("tracker-card")).toHaveCount(1);
    await expect(card(page, "habits:floss")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("tracker-detail")).toBeVisible();
    await expect(page).toHaveURL(/tracker=habits%3Afloss/);

    // Back: the filter has the focus again; nothing matches "zz".
    await page.keyboard.press("Escape");
    await expect(filter).toBeFocused();
    await filter.fill("zz");
    await expect(page.getByTestId("track-no-match")).toBeVisible();
    // Escape clears it and hands the keys to the cards.
    await page.keyboard.press("Escape");
    await expect(filter).toHaveValue("");
    await expect(page.getByTestId("tracker-card")).toHaveCount(4);
    await expect(page.locator('[data-testid="tracker-card"]:focus')).toHaveCount(1);
    // `f` asks for the filter again.
    await page.keyboard.press("f");
    await expect(filter).toBeFocused();
});

test("1–9 follow reading order and hjkl move by screen position", async ({page}) => {
    // Wide enough for three columns: weight run floss / mood.
    await page.setViewportSize({width: 1900, height: 1000});
    await openTrack(page);
    await toCards(page);
    const weight = card(page, "body:weight");
    const run = card(page, "fitness:run");
    const floss = card(page, "habits:floss");
    const mood = card(page, "mood");
    // The numbers shown are the reading order (4 no longer jumps down the page).
    await expect(weight).toHaveAttribute("data-number", "1");
    await expect(run).toHaveAttribute("data-number", "2");
    await expect(floss).toHaveAttribute("data-number", "3");
    await expect(mood).toHaveAttribute("data-number", "4");

    await page.keyboard.press("4");
    await expect(mood).toBeFocused();
    await page.keyboard.press("k");
    await expect(weight).toBeFocused();
    await page.keyboard.press("l");
    await expect(run).toBeFocused();
    await page.keyboard.press("l");
    await expect(floss).toBeFocused();
    // At the right edge `l` stays.
    await page.keyboard.press("l");
    await expect(floss).toBeFocused();
    // The only card below is mood.
    await page.keyboard.press("j");
    await expect(mood).toBeFocused();
    await page.keyboard.press("h");
    await expect(mood).toBeFocused();
    await page.keyboard.press("k");
    await page.keyboard.press("o");
    await expect(page.getByTestId("tracker-detail")).toBeVisible();
    await expect(page).toHaveURL(/tracker=body%3Aweight/);
});

test("the detail page logs like its card", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("4");
    await expect(card(page, "mood")).toBeFocused();
    await page.keyboard.press("Enter");
    const detail = page.getByTestId("tracker-detail");
    await expect(detail).toBeVisible();
    const log = detail.getByTestId("detail-log");
    await expect(log).toBeVisible();

    await page.keyboard.press("i");
    const field = log.getByTestId("tracker-value");
    await expect(field).toBeFocused();
    await field.fill("3");
    await field.press("Enter");
    await expect(page.getByTestId("notice")).toContainText("Logged");
    await expect.poll(() => books("log.journal")).toMatch(/2026-12-07\n {4}\(mood\) {2}3 pts/);
    await expect(detail.getByTestId("entries")).toContainText("3 pts");
    // No `commodity pts` directive: the prompt asks (Not now with Escape).
    const prompt = page.getByTestId("commodity-prompt");
    await expect(prompt).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(prompt).toBeHidden();

    // A check's detail checks off with space.
    await page.keyboard.press("Escape");
    await toCards(page);
    await page.keyboard.press("3");
    await page.keyboard.press("o");
    await expect(page).toHaveURL(/tracker=habits%3Afloss/);
    await expect(page.getByTestId("detail-log").getByTestId("check-off")).toBeVisible();
    const before = count("log.journal", "(habits:floss)  1");
    await page.keyboard.press(" ");
    await expect.poll(() => count("log.journal", "(habits:floss)  1")).toBe(before + 1);
});

test("quick log: pin a check, pick it with ⌘⌥1 from anywhere, space checks it off", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    const input = box.getByTestId("quick-log-input");
    await expect(input).toBeFocused();
    await input.fill("floss");
    await expect(box.getByTestId("quick-log-preview")).toContainText("habits:floss");
    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText("Pinned habits:floss as");
    await expect(box.locator('[data-testid="quick-log-slot"][data-key="1"]')).toContainText("habits:floss");
    await page.keyboard.press("Escape");
    await expect(box).toBeHidden();

    // From the page (the filter field even): ⌘⌥1 opens the logger with it picked.
    await page.keyboard.press("f");
    await page.keyboard.press(slot(1));
    await expect(box).toBeVisible();
    await expect(box.getByTestId("quick-log-pick")).toHaveText("habits:floss");
    await expect(box.getByTestId("quick-log-preview")).toContainText("habits:floss");
    const before = count("log.journal", "(habits:floss)  1");
    await page.keyboard.press(" ");
    await expect(box).toBeHidden();
    await expect.poll(() => count("log.journal", "(habits:floss)  1")).toBe(before + 1);

    // Unpin it again, so the in-memory favourites start empty for the rest.
    await page.keyboard.press("Escape");
    await page.keyboard.press("q");
    await page.keyboard.press(slot(1));
    await expect(box.getByTestId("quick-log-pick")).toHaveText("habits:floss");
    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText("Unpinned habits:floss");
    await page.keyboard.press("Escape");
});

test("quick log: a picked favourite takes a number and Enter, on the date chip's day", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    const input = box.getByTestId("quick-log-input");
    await input.fill("run 1");
    await expect(box.getByTestId("quick-log-preview")).toContainText("fitness:run");
    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText("Pinned fitness:run");
    await input.fill("");
    await page.keyboard.press(slot(1));
    await expect(box.getByTestId("quick-log-pick")).toHaveText("fitness:run");

    // A date word moves the chip; the number logs on that day.
    await input.fill("1.5 yesterday");
    await expect(box.getByTestId("quick-log-preview")).toContainText("1.5 mi on 2026-12-06");
    await expect(box.getByTestId("quick-log-date")).toContainText("Yesterday");
    await input.press("Enter");
    await expect(box).toBeHidden();
    await expect.poll(() => books("log.journal")).toMatch(/2026-12-06\n {4}\(fitness:run\) {2}1\.5 mi/);

    // Unpin.
    await page.keyboard.press("q");
    await page.keyboard.press(slot(1));
    await expect(box.getByTestId("quick-log-pick")).toHaveText("fitness:run");
    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText("Unpinned fitness:run");
    await page.keyboard.press("Escape");
});

test("quick log: cash $5 coffee shows the entry, an ambiguous word asks, Enter writes", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    const input = box.getByTestId("quick-log-input");

    // `c` could be cash or coffee: the logger asks.
    await input.fill("c $5 coffee");
    const ask = box.getByTestId("quick-log-ask");
    await expect(ask).toContainText("assets:cash");
    await expect(ask).toContainText("expenses:coffee");
    await input.press("Enter");
    await expect(input).toHaveValue("assets:cash $5 coffee");

    // Always shown before it is written.
    const entry = box.getByTestId("quick-log-entry");
    await expect(entry).toContainText("expenses:coffee  $5");
    await expect(entry).toContainText("assets:cash");
    expect(books("log.journal")).not.toContain("expenses:coffee  $5\n");
    await input.press("Enter");
    await expect(box).toBeHidden();
    await expect.poll(() => books("log.journal")).toMatch(/2026-12-07\n {4}expenses:coffee {2}\$5\n {4}assets:cash\n/);
});

test("⌘P finds trackers as well as reports, and opens a tracker's detail", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("ControlOrMeta+Shift+KeyP");
    const palette = page.getByTestId("palette");
    await expect(palette).toBeVisible();
    await page.keyboard.type("floss");
    const found = palette.locator('[data-testid="palette-find"][data-kind="tracker"]');
    await expect(found).toContainText("habits:floss");
    await expect(found).toContainText("Tracker");
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("tracker-detail")).toBeVisible();
    await expect(page).toHaveURL(/tracker=habits%3Afloss/);
});

test("the + button is on every tab", async ({page}) => {
    await openTrack(page);
    const fab = page.locator('button.btn-circle[data-action="quick-log"]');
    await expect(fab).toBeVisible();
    await page.goto(`${TRACK_SERVER_URL}/app/#token=${API_TOKEN}`);
    await expect(fab).toBeVisible();
});

test("a new tracker in an undeclared unit asks to add its commodity", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("N");
    const dialog = page.getByTestId("new-tracker");
    await expect(dialog).toBeVisible();
    // The books' accounts are offered, but not one that is a tracker already.
    const account = dialog.getByTestId("new-tracker-account");
    const offered = page.locator('[role="option"]');
    await account.fill("cash");
    await expect(offered).toContainText(["assets:cash"]);
    await account.fill("fitness:run");
    await expect(offered.filter({hasText: /^\s*fitness:run\s*$/})).toHaveCount(0);
    await account.fill("ass:ca");
    await account.press("ArrowDown");
    await account.press("Enter");
    await expect(account).toHaveValue("assets:cash");
    await expect(dialog).toBeVisible();
    // The books' commodities are offered for the unit.
    await dialog.getByTestId("new-tracker-unit").fill("m");
    await expect(offered.first()).toHaveText(/^\s*mi\s*$/);
    // Any other name makes a new one.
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
    await toCards(page);
    await page.keyboard.press("g");
    await page.keyboard.press("a");
    // Accounts is a Settings section, on the folder's journal.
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

// ---------------------------------------------------------------------------
// Full entry and entry templates. Last in the file: these add
// trackers (reading:*, fitness:lift:*) the card counts above don't expect.
// ---------------------------------------------------------------------------

/** Full entry's rows, and one row's field. */
function rows(page: Page) {
    return page.getByTestId("full-entry-row");
}

function field(page: Page, row: number, name: "account" | "amount" | "commodity" | "comment") {
    return rows(page).nth(row).getByTestId(`full-entry-${name}`);
}

async function fillRow(page: Page, row: number, account: string, amount: string, commodity: string): Promise<void> {
    await field(page, row, "account").fill(account);
    await field(page, row, "amount").fill(amount);
    await field(page, row, "commodity").fill(commodity);
}

test("full entry: a book of two rows is one transaction, and shows on its card", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("Q");
    const box = page.getByTestId("quick-log");
    await expect(box.getByTestId("full-entry")).toBeVisible();
    await expect(box.getByTestId("full-entry-description")).toBeFocused();
    await box.getByTestId("full-entry-description").fill("The Left Hand of Darkness");
    await box.getByTestId("full-entry-tags").fill("author:Le Guin, format:audio");
    await fillRow(page, 0, "reading:books", "1", "book");
    // mod+Enter adds a row after the focused one, and focuses its account.
    await field(page, 0, "commodity").press("ControlOrMeta+Enter");
    await expect(rows(page)).toHaveCount(2);
    await expect(field(page, 1, "account")).toBeFocused();
    await fillRow(page, 1, "reading:minutes", "540", "min");

    const text = box.getByTestId("full-entry-text");
    await expect(text).toContainText("2026-12-07 The Left Hand of Darkness  ; author:Le Guin, format:audio");
    await expect(text).toContainText("(reading:minutes)  540 min");
    await field(page, 1, "amount").press("Enter");
    await expect(box).toBeHidden();
    await expect
        .poll(() => books("main.journal"))
        .toMatch(/2026-12-07 The Left Hand of Darkness {2}; author:Le Guin, format:audio\n {4}\(reading:books\) +1 book\n {4}\(reading:minutes\) +540 min\n/);
    await expect(card(page, "reading:books")).toBeVisible();
    await expect(card(page, "reading:minutes")).toContainText("540");
});

test("full entry: a lift with a level row; rows move with alt+arrows and go with mod+Backspace", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    // Tab from an empty line opens full entry.
    await box.getByTestId("quick-log-input").press("Tab");
    await expect(box.getByTestId("full-entry")).toBeVisible();
    await box.getByTestId("full-entry-description").fill("Lift");
    await box.getByTestId("full-entry-tags").fill("session:A");
    await fillRow(page, 0, "fitness:lift:squat:weight", "225", "lb");
    await rows(page).nth(0).getByTestId("full-entry-level").check();
    await field(page, 0, "account").press("ControlOrMeta+Enter");
    await fillRow(page, 1, "fitness:lift:squat:reps", "15", "rep");
    await field(page, 1, "account").press("ControlOrMeta+Enter");
    await fillRow(page, 2, "fitness:lift:squat:volume", "3375", "lb");
    await field(page, 2, "comment").fill("3x5");

    // The weight row goes last: alt+↓ twice from its account.
    await field(page, 0, "account").focus();
    await page.keyboard.press("Alt+ArrowDown");
    await page.keyboard.press("Alt+ArrowDown");
    await expect(field(page, 2, "account")).toHaveValue("fitness:lift:squat:weight");
    await expect(field(page, 2, "account")).toBeFocused();
    await page.keyboard.press("Alt+ArrowUp");
    await expect(field(page, 1, "account")).toHaveValue("fitness:lift:squat:weight");
    await page.keyboard.press("Alt+ArrowDown");
    // A stray row, removed with mod+Backspace.
    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(rows(page)).toHaveCount(4);
    await page.keyboard.press("ControlOrMeta+Backspace");
    await expect(rows(page)).toHaveCount(3);

    const text = box.getByTestId("full-entry-text");
    await expect(text).toContainText("(fitness:lift:squat:weight)  = 225 lb");
    await field(page, 0, "amount").press("Enter");
    await expect(box).toBeHidden();
    await expect
        .poll(() => books("main.journal"))
        .toMatch(
            /2026-12-07 Lift {2}; session:A\n {4}\(fitness:lift:squat:reps\) +15 rep\n {4}\(fitness:lift:squat:volume\) +3375 lb {2}; 3x5\n {4}\(fitness:lift:squat:weight\) += 225 lb\n/
        );
});

test("full entry: save as template, the template prefills, pin it to ⌘⌥1", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("Q");
    const box = page.getByTestId("quick-log");
    await box.getByTestId("full-entry-description").fill("Novel");
    await box.getByTestId("full-entry-tags").fill("format:paper");
    await fillRow(page, 0, "reading:books", "1", "book");
    await field(page, 0, "commodity").press("ControlOrMeta+Enter");
    await fillRow(page, 1, "reading:pages", "300", "page");
    await box.getByTestId("full-entry-save").check();
    await box.getByTestId("full-entry-save-name").fill("Novel");
    await expect(box.getByTestId("full-entry-text")).toContainText("template:Novel");
    await field(page, 1, "amount").press("Enter");
    await expect(box).toBeHidden();
    await expect.poll(() => count("main.journal", "template:Novel")).toBe(1);

    // The quick line finds it by name; Tab opens it prefilled, amounts as hints.
    await page.keyboard.press("q");
    await box.getByTestId("quick-log-input").fill("nov");
    await expect(box.locator('[data-testid="quick-log-template"][data-name="Novel"]')).toBeVisible();
    await box.getByTestId("quick-log-input").press("Tab");
    await expect(box.getByTestId("full-entry-title")).toHaveText("From the template Novel");
    await expect(box.getByTestId("full-entry-description")).toHaveValue("Novel");
    await expect(box.getByTestId("full-entry-tags")).toHaveValue("format:paper");
    await expect(field(page, 1, "account")).toHaveValue("reading:pages");
    await expect(field(page, 1, "amount")).toHaveValue("");
    await expect(field(page, 1, "amount")).toHaveAttribute("placeholder", "300");
    // The first amount has the keys; Tab walks to the next.
    await expect(field(page, 0, "amount")).toBeFocused();
    await page.keyboard.type("1");
    await page.keyboard.press("Tab");
    await expect(field(page, 1, "amount")).toBeFocused();

    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText(`Pinned Novel (template) as ${process.platform === "darwin" ? "⌘⌥" : "Ctrl+Alt+"}1`);
    // An amount was typed: Escape asks once.
    await page.keyboard.press("Escape");
    await expect(box.getByTestId("quick-log-confirm-discard")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(box).toBeHidden();

    // ⌘⌥1 from the page opens it; the entry made from it doesn't carry the tag.
    await page.keyboard.press(slot(1));
    await expect(box.getByTestId("full-entry-title")).toHaveText("From the template Novel");
    await expect(field(page, 0, "amount")).toBeFocused();
    await page.keyboard.type("1");
    await page.keyboard.press("Tab");
    await page.keyboard.type("120");
    await expect(box.getByTestId("full-entry-text")).toContainText("120 page");
    await expect(box.getByTestId("full-entry-text")).not.toContainText("template:");
    await page.keyboard.press("Enter");
    await expect(box).toBeHidden();
    await expect.poll(() => count("main.journal", "(reading:pages)  120 page")).toBe(1);
    expect(count("main.journal", "template:Novel")).toBe(1);

    // Unpin, so the favourites start empty for anything after.
    await page.keyboard.press(slot(1));
    await expect(box.getByTestId("full-entry-title")).toHaveText("From the template Novel");
    await page.keyboard.press(PIN);
    await expect(page.getByTestId("notice")).toContainText("Unpinned Novel (template)");
    await page.keyboard.press("Escape");
});

test("Use as template… makes an existing entry a template", async ({page}) => {
    await openTrack(page, "?tracker=fitness%3Arun&journal=main.journal&interval=W");
    const detail = page.getByTestId("tracker-detail");
    await expect(detail.getByTestId("entries")).toBeVisible();
    await page.keyboard.press("T");
    const dialog = page.getByTestId("use-template");
    await expect(dialog).toBeVisible();
    await expect(dialog.getByTestId("use-template-name")).toBeFocused();
    await page.keyboard.type("Run");
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("notice")).toContainText("is the template Run now");
    await expect.poll(() => count("log.journal", "template:Run")).toBe(1);

    // It is offered by the quick line now.
    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    await box.getByTestId("quick-log-input").fill("Run");
    await expect(box.locator('[data-testid="quick-log-template"][data-name="Run"]')).toBeVisible();
    await page.keyboard.press("Escape");
});

test("full entry: real rows that don't balance are refused, and the logger says why", async ({page}) => {
    await openTrack(page);
    await toCards(page);
    await page.keyboard.press("Q");
    const box = page.getByTestId("quick-log");
    await box.getByTestId("full-entry-description").fill("Bookshop");
    await fillRow(page, 0, "expenses:coffee", "18", "$");
    await rows(page).nth(0).getByTestId("full-entry-real").check();
    await field(page, 0, "commodity").press("ControlOrMeta+Enter");
    await fillRow(page, 1, "assets:cash", "-15", "$");
    await rows(page).nth(1).getByTestId("full-entry-real").check();

    const error = box.getByTestId("full-entry-error");
    await expect(error).toContainText("don't balance: they add up to 3 $");
    await field(page, 1, "amount").press("Enter");
    await expect(box).toBeVisible();
    await expect(error).toContainText("don't balance");
    expect(count("main.journal", "Bookshop") + count("log.journal", "Bookshop")).toBe(0);

    // Leaving the paying row empty balances it.
    await field(page, 1, "amount").fill("");
    await expect(box.getByTestId("full-entry-text")).toContainText("assets:cash");
    await expect(error).toBeHidden();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await expect(box).toBeHidden();
    expect(count("main.journal", "Bookshop") + count("log.journal", "Bookshop")).toBe(0);
});

// ---------------------------------------------------------------------------
// A second journal with a tracker of the same account. Last of all: from here
// on every line for fitness:run has two journals to go to.
// ---------------------------------------------------------------------------

test("an account tracked in two journals: quick log asks which, and writes only there", async ({page}) => {
    writeFileSync(join(import.meta.dirname, "..", TRACK_COPY, "personal.journal"), "account fitness:run  ; track: sum, unit: mi\n");
    await openTrack(page);
    await expect(card(page, "fitness:run")).toHaveCount(2);
    await toCards(page);
    const before = ["main.journal", "log.journal"].map((file) => books(file));

    await page.keyboard.press("q");
    const box = page.getByTestId("quick-log");
    const input = box.getByTestId("quick-log-input");
    await input.fill("7.7 run ; two books");
    const which = box.getByTestId("quick-log-which");
    await expect(which.getByRole("option")).toHaveText(["main", "personal"]);
    expect(books("personal.journal")).not.toContain("7.7 mi");

    await input.press("ArrowDown");
    await expect(which.getByRole("option", {selected: true})).toHaveText("personal");
    await input.press("Enter");
    // Picking shows the entry and its journal; the next Enter writes it.
    await expect(box.getByTestId("quick-log-preview")).toContainText("personal");
    await input.press("Enter");

    await expect(box).toBeHidden();
    await expect.poll(() => books("personal.journal")).toMatch(/2026-12-07 two books\n {4}\(fitness:run\) +7\.7 mi\n/);
    expect(["main.journal", "log.journal"].map((file) => books(file))).toEqual(before);
});
