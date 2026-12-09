// Reporter's assistant (plan 57 phase 8) end to end, against the server on
// :5185: a scratch copy of the CLI's `books` fixture (target/e2e-reporter-ai,
// staged fresh per run) whose model is the script in
// e2e/fixtures/assistant-script.json (LEDGELINE_AI_FAKE). The script answers
// by the user's message, so every test asks its own question in its own chat.
// The tools behind the scripted calls are the real ones (run_source through
// the §3 validator, the file proposals, the tracker writer), under the real
// tier checks, over the real files.
//
// Profiles live in the server's memory (prefs-in-browser), gone when it stops.
// Each test makes sure of the profile through the API first, so any of them
// can run alone.
//
// A release binary ($LEDGELINE_REPORTER_BIN) has no test fakes and ignores
// LEDGELINE_AI_FAKE, so the spec skips there.

import {existsSync, readFileSync} from "node:fs";
import {expect, test, type APIRequestContext, type Locator, type Page} from "@playwright/test";
import {AI_SERVER_URL, API_TOKEN} from "../playwright.config";
import {openApp} from "./helpers";

const COPY = new URL("../../../target/e2e-reporter-ai/", import.meta.url);
const read = (path: string): string => readFileSync(new URL(path, COPY), "utf8");

/** The profile every conversation runs on: a local server (never reached: the script answers). */
const PROFILE = {id: "scripted-local", name: "Scripted local", url: "http://127.0.0.1:9/v1", model: "scripted"};

const auth = {Authorization: `Bearer ${API_TOKEN}`};

test.skip(process.env.LEDGELINE_REPORTER_BIN !== undefined, "a release binary has no scripted model (needs --features test-fakes)");

interface AiConfig {
    profiles: {id: string; access: string; capabilities: unknown}[];
    active: string | null;
}

async function aiConfig(request: APIRequestContext): Promise<AiConfig> {
    const response = await request.get(`${AI_SERVER_URL}/api/ai/config`, {headers: auth});
    expect(response.ok(), await response.text()).toBe(true);
    return (await response.json()) as AiConfig;
}

/** The scripted profile exists, may propose and is the one in use. Skips on a server with no script. */
async function ensureProfile(request: APIRequestContext): Promise<void> {
    let config = await aiConfig(request);
    const existing = config.profiles.find((p) => p.id === PROFILE.id);
    if (existing === undefined || existing.access !== "propose" || config.active !== PROFILE.id) {
        const put = await request.put(`${AI_SERVER_URL}/api/ai/profiles/${PROFILE.id}`, {
            headers: auth,
            data: {profile: {name: PROFILE.name, kind: "openai-compatible", url: PROFILE.url, model: PROFILE.model, access: "propose"}},
        });
        expect(put.ok(), await put.text()).toBe(true);
        const made = await request.put(`${AI_SERVER_URL}/api/ai/default`, {headers: auth, data: {id: PROFILE.id}});
        expect(made.ok(), await made.text()).toBe(true);
        config = await aiConfig(request);
    }
    const profile = config.profiles.find((p) => p.id === PROFILE.id);
    test.skip(profile?.capabilities === null, "this server has no scripted model: build it with `cargo build -p ledgeline-reporter --features test-fakes`");
}

/** Open the app and the assistant panel with the keyboard (once the server says it's on). */
async function openPanel(page: Page): Promise<Locator> {
    await openApp(page, AI_SERVER_URL);
    const panel = page.getByTestId("assistant-panel");
    // The status is read on load; until it is, mod+j does nothing.
    await expect(async () => {
        if (!(await panel.isVisible())) await page.keyboard.press("ControlOrMeta+j");
        await expect(panel).toBeVisible({timeout: 1_000});
    }).toPass({timeout: 15_000});
    await expect(panel.getByTestId("chat-input")).toBeFocused();
    return panel;
}

/** Type a message, send it with Enter, and wait for the turn to end. */
async function ask(page: Page, text: string): Promise<void> {
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("chat-user").last()).toHaveText(text);
    await expect(page.getByTestId("chat-busy")).toHaveCount(0, {timeout: 30_000});
    await expect(page.getByTestId("chat-error")).toHaveCount(0);
}

/** Approve the card from the keyboard and wait for it to be applied. */
async function approve(page: Page, card: Locator): Promise<void> {
    await expect(card).toHaveAttribute("data-state", "pending");
    await expect(card.locator('[data-testid="proposal-check"][data-ok="false"]')).toHaveCount(0);
    const button = card.getByTestId("proposal-approve");
    await expect(button).toBeEnabled();
    await button.focus();
    await page.keyboard.press("Enter");
    await expect(card.getByTestId("proposal-applied")).toBeVisible();
    await expect(card).toHaveAttribute("data-state", "applied");
}

/** Today on this machine, as the server reads "today". */
function today(): string {
    const now = new Date();
    return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
}

test("mod+j opens the panel; run_source answers with a table from the books", async ({page, request}) => {
    await ensureProfile(request);
    const panel = await openPanel(page);
    await ask(page, "Show me spending by month");

    await expect(panel.getByTestId("chat-assistant").last()).toContainText("Here is your spending by month");
    await expect(panel.getByTestId("chat-tool-call").first()).toContainText("run_source");
    await expect(panel.getByTestId("chat-dataset")).toContainText("Dataset d1");
    await expect(panel.getByTestId("chat-view")).toContainText("Spending by month");

    // Reporter has no full view: the panel's results link opens them over the report.
    await panel.getByTestId("chat-results-link").getByRole("button").click();
    const results = page.getByTestId("assistant-results");
    await expect(results).toBeVisible();
    const table = results.getByTestId("dataset-table");
    await expect(table).toBeVisible();
    await expect(table).toContainText("expenses");
    await page.keyboard.press("Escape");
    await expect(results).toHaveCount(0);
    // Closing the results brings the chat back.
    await expect(panel).toBeVisible();

    // mod+j again closes the panel.
    await page.keyboard.press("ControlOrMeta+j");
    await expect(panel).toHaveCount(0);
});

test("propose_block: a block for the Health report, approved, then opened", async ({page, request}) => {
    await ensureProfile(request);
    const before = read("reports/health.md");
    expect(before).not.toContain("Routine calendar");

    const panel = await openPanel(page);
    await ask(page, "Add a routine calendar to my health report");

    const card = panel.getByTestId("proposal-card");
    await expect(card).toHaveCount(1);
    await expect(card).toHaveAttribute("data-kind", "block");
    await expect(card).toContainText("Proposed report block");
    const added = card.getByTestId("proposal-diff").first().locator('[data-kind="add"]');
    // Case-sensitive: the heading's "Routine calendar" is an added line too.
    await expect(added.filter({hasText: /\bCalendar\b/})).toHaveCount(1);
    // Proposing wrote nothing.
    expect(read("reports/health.md")).toBe(before);

    await approve(page, card);
    const written = read("reports/health.md");
    expect(written).toContain("## Routine calendar");
    expect(written).toContain("bal routine:stretch -D --count");
    expect(written.startsWith(before.slice(0, 40))).toBe(true);

    // Open report shows it.
    await card.getByTestId("proposal-open-report").click();
    await expect(page).toHaveURL(/report=reports%2Fhealth\.md/);
});

test("propose_entries: today's stretch, approved, written to the tracker's file", async ({page, request}) => {
    await ensureProfile(request);
    const before = read("tracking.journal");

    const panel = await openPanel(page);
    await ask(page, "I stretched today");

    const card = panel.getByTestId("proposal-card");
    await expect(card).toHaveCount(1);
    await expect(card).toHaveAttribute("data-kind", "entries");
    await expect(card).toContainText("Proposed tracker entries");
    await expect(card).toContainText("routine:stretch");
    expect(read("tracking.journal")).toBe(before);
    // Entries open no report.
    await approve(page, card);
    await expect(card.getByTestId("proposal-open-report")).toHaveCount(0);

    const written = read("tracking.journal");
    expect(written).toContain(`${today()} morning stretch`);
    expect(written.length).toBeGreaterThan(before.length);
});

test("propose_report: a new report file, approved, and in the folder's list", async ({page, request}) => {
    await ensureProfile(request);
    expect(existsSync(new URL("reports/coffee.md", COPY))).toBe(false);

    const panel = await openPanel(page);
    await ask(page, "Make me a coffee report");

    const card = panel.getByTestId("proposal-card");
    await expect(card).toHaveCount(1);
    await expect(card).toHaveAttribute("data-kind", "report");
    await expect(card).toContainText("Proposed report");
    expect(existsSync(new URL("reports/coffee.md", COPY))).toBe(false);

    await approve(page, card);
    const written = read("reports/coffee.md");
    expect(written).toMatch(/^---\n/);
    expect(written).toContain("type: report");
    expect(written).toContain("title: Coffee");
    expect(written).toContain("bal expenses:food -M");

    // The folder's list has it (re-read after the write), and Open report shows it.
    // MERGE SEAM (A): the list is the Browse drawer now (plan 58 U4).
    await page.getByTestId("reports-bar").locator('[data-action="browse"]').click();
    await expect(page.getByTestId("browse-list")).toContainText("Coffee");
    await page.getByTestId("browse-drawer").getByRole("button", {name: "Close"}).first().click();
    await expect(page.getByTestId("browse-drawer")).toBeHidden();
    await card.getByTestId("proposal-open-report").click();
    await expect(page).toHaveURL(/report=reports%2Fcoffee\.md/);
});

test("Settings lists the profile the assistant uses", async ({page, request}) => {
    await ensureProfile(request);
    await openApp(page, AI_SERVER_URL);
    await page.keyboard.press("ControlOrMeta+,");
    // MERGE SEAM (A): Settings is a page; the assistant has its own section (plan 58 U2).
    await page.getByTestId("settings-tab-assistant").click();
    const settings = page.getByTestId("settings-assistant");
    await expect(settings).toBeVisible();
    await expect(settings.getByTestId("ai-state")).toContainText(`The assistant is on, using ${PROFILE.name}`);
    await expect(settings.getByTestId("ai-profile").filter({hasText: PROFILE.name})).toHaveCount(1);
});
