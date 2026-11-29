// The assistant (plan 49) end to end, against the assistant engine on :5090: a
// scratch copy of sample.journal (target/e2e-ai/, staged fresh per run) whose
// model is the script in fixtures/ai-e2e/script.json (LEDGELINE_AI_FAKE). The
// script answers by the user's message ("groceries by month", "add the
// coffee", "net worth report"), so every test asks its own question in its own
// chat and none can take another's turns. The tools behind the scripted calls
// are the real ones, under the real tier checks, over the real journal.
//
// Profiles live in the engine's memory (prefs-in-browser), shared by every
// browser context and gone when the engine stops. So the order matters once:
// "hidden when unconfigured" must see the engine before any profile exists,
// and it is first in the file (one worker runs a file's tests in order). The
// conversation tests don't lean on the Settings test: each makes sure of the
// profile through the API first, so any of them can run alone.
//
// CI runs the Nix release binary, which has no test fakes and ignores
// LEDGELINE_AI_FAKE, so the spec skips there ($LEDGELINE_BIN is set).

import {readFileSync} from "node:fs";
import {expect, test, type APIRequestContext, type Locator, type Page} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const AI_API = "http://127.0.0.1:5090";
const COPY = new URL("../../target/e2e-ai/", import.meta.url);

/** The profile every conversation runs on: a local server (never reached: the script answers). */
const PROFILE = {id: "scripted-local", name: "Scripted local", url: "http://127.0.0.1:9/v1", model: "scripted"};

test.skip(process.env.LEDGELINE_BIN !== undefined, "CI's release binary has no scripted model (needs --features test-fakes)");

test.beforeEach(async ({page}) => {
    await page.addInitScript(
        ([url, token]) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token})),
        [AI_API, API_TOKEN]
    );
});

const auth = {Authorization: `Bearer ${API_TOKEN}`};

interface ConfigProfile {
    id: string;
    access: string;
    capabilities: unknown;
}

interface AiConfig {
    profiles: ConfigProfile[];
    active: string | null;
}

async function aiConfig(request: APIRequestContext): Promise<AiConfig> {
    const response = await request.get(`${AI_API}/api/ai/config`, {headers: auth});
    expect(response.ok()).toBe(true);
    return (await response.json()) as AiConfig;
}

/**
 * The scripted profile exists, may propose and is the one in use: created
 * through the API unless the Settings test already made it (saving one again
 * would close every open chat). Skips when the engine has no script: only a
 * scripted engine reports a profile's capabilities before anyone checks it.
 */
async function ensureProfile(request: APIRequestContext): Promise<void> {
    let config = await aiConfig(request);
    const existing = config.profiles.find((p) => p.id === PROFILE.id);
    if (existing === undefined || existing.access !== "propose" || config.active !== PROFILE.id) {
        const put = await request.put(`${AI_API}/api/ai/profiles/${PROFILE.id}`, {
            headers: auth,
            data: {profile: {name: PROFILE.name, kind: "openai-compatible", url: PROFILE.url, model: PROFILE.model, access: "propose"}},
        });
        expect(put.ok(), await put.text()).toBe(true);
        const made = await request.put(`${AI_API}/api/ai/default`, {headers: auth, data: {id: PROFILE.id}});
        expect(made.ok(), await made.text()).toBe(true);
        config = await aiConfig(request);
    }
    const profile = config.profiles.find((p) => p.id === PROFILE.id);
    test.skip(profile?.capabilities === null, "this engine has no scripted model: build it with `cargo build -p ledgeline --features test-fakes`");
}

/**
 * Every transaction in sample.journal: its dates are fixed (2024–2026), and the
 * journal's default window is the last 90 days, which can hold none of them.
 */
const JOURNAL = "/?from=2000-01-01&to=2099-12-31";

/** The journal has mounted (and with it its key layer), rows or not. */
async function journalReady(page: Page): Promise<void> {
    await expect(page.getByRole("textbox", {name: "Search transactions"})).toBeVisible();
    await expect(page.getByText(/\d+ transactions?/).first()).toBeVisible();
}

/** Open the journal, wait for the assistant to be on, and open its panel with the keyboard. */
async function openPanel(page: Page): Promise<void> {
    await page.goto(JOURNAL);
    await journalReady(page);
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(page.getByTestId("assistant-panel")).toBeVisible();
    await expect(page.getByTestId("chat-input")).toBeFocused();
}

/**
 * Open the full view with `g a` from the journal; its input takes focus.
 */
async function openFullView(page: Page): Promise<Locator> {
    await page.goto(JOURNAL);
    await journalReady(page);
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await page.keyboard.press("g");
    await page.keyboard.press("a");
    await expect(page).toHaveURL(/\/assistant/);
    const view = page.getByTestId("assistant-view");
    await expect(view).toBeVisible();
    await expect(view.getByTestId("chat-input")).toBeFocused();
    return view;
}

/** Type a message into the focused chat input and send it with Enter; wait for the turn to end. */
async function ask(page: Page, text: string): Promise<void> {
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("chat-user").last()).toHaveText(text);
    await expect(page.getByTestId("chat-busy")).toHaveCount(0, {timeout: 30_000});
    await expect(page.getByTestId("chat-error")).toHaveCount(0);
}

const journalCopy = (): string => readFileSync(new URL("sample.journal", COPY), "utf8");

test("the assistant is absent until a profile exists, and Settings says it's off", async ({page}) => {
    // Settings first: once its Assistant tab has read the engine's config, the
    // status the rest of the app gates on has been read too.
    await page.goto("/settings?tab=assistant");
    const panel = page.getByTestId("settings-assistant");
    await expect(panel.getByTestId("ai-state")).toContainText("The assistant is off.");
    await expect(panel.getByText("No profiles yet.")).toBeVisible();
    await expect(panel.getByTestId("ai-add")).toBeVisible();

    // To the journal by keyboard (an in-app navigation, so the status stays read).
    await page.keyboard.press("g");
    await page.keyboard.press("j");
    await expect(page).toHaveURL(/\/$|\/\?/);
    await journalReady(page);

    await expect(page.getByTestId("assistant-button")).toHaveCount(0);
    await page.keyboard.press("ControlOrMeta+j");
    await expect(page.getByTestId("assistant-panel")).toHaveCount(0);
    await page.keyboard.press("g");
    await page.keyboard.press("a");
    await expect(page).not.toHaveURL(/\/assistant/);
});

test("Settings › Assistant adds a local profile, which turns the assistant on", async ({page}) => {
    await page.goto("/settings?tab=assistant");
    const panel = page.getByTestId("settings-assistant");
    await expect(panel.getByTestId("ai-state")).toBeVisible();

    // A rerun against an engine that already has the profile (say, the
    // conversation tests ran first) has nothing to add.
    test.skip((await panel.getByTestId("ai-profile").count()) > 0, "the engine already has a profile");

    await panel.getByTestId("ai-add").click();
    const editor = panel.getByTestId("ai-profile-editor");
    await expect(editor).toBeVisible();
    await editor.getByTestId("ai-name").fill(PROFILE.name);
    // The id follows the name until it is edited.
    await expect(editor.getByTestId("ai-id")).toHaveValue(PROFILE.id);
    await expect(editor.getByTestId("ai-kind")).toHaveValue("openai-compatible");
    // Typing the address asks the server what it serves (half a second later):
    // nothing listens on :9, so no models are found, and the form says nothing.
    await editor.getByTestId("ai-url").fill(PROFILE.url);
    await expect(editor.getByTestId("ai-network")).toContainText("on your network");
    await editor.getByTestId("ai-model").fill(PROFILE.model);
    // A server on this machine starts at Propose, with no third-party warning.
    await expect(editor.getByTestId("ai-access-propose")).toBeChecked();
    await editor.getByTestId("ai-save").click();

    await expect(editor).toHaveCount(0);
    await expect(panel.getByTestId("ai-warning-read")).toHaveCount(0);
    const row = panel.getByTestId("ai-profile");
    await expect(row).toHaveCount(1);
    await expect(row).toContainText(PROFILE.name);
    await expect(row).toContainText("default");
    await expect(panel.getByTestId("ai-state")).toContainText(`The assistant is on, using ${PROFILE.name}`);
    await expect(panel.getByTestId("ai-discovered")).toHaveCount(0);

    // …and everywhere else: the header button appears, and mod+j opens the panel.
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(page.getByTestId("assistant-panel")).toBeVisible();
    await expect(page.getByTestId("assistant-panel")).toContainText(PROFILE.name);
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("assistant-panel")).toHaveCount(0);
});

test("Settings digit 9 is Assistant while Books is hidden", async ({page}) => {
    // sample.journal has no accrual helpers, so there is no Books tab and the
    // digits number the tabs that are there.
    await page.goto("/settings?tab=appearance");
    await expect(page.getByRole("tab", {name: "Appearance"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByRole("tab", {name: "Books"})).toHaveCount(0);

    await page.keyboard.press("9");

    await expect(page.getByRole("tab", {name: "Assistant"})).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("settings-assistant")).toBeVisible();
});

test("groceries by month: a tool call, a chart, an answer, and the dataset as a table or a chart", async ({page, request}) => {
    await ensureProfile(request);
    await openPanel(page);
    await ask(page, "Show me groceries by month");

    const transcript = page.getByTestId("chat-transcript");
    await expect(transcript.getByTestId("chat-assistant").last()).toContainText("Here are your groceries by month");
    await expect(transcript.getByTestId("chat-tool-call").first()).toContainText("Used hledger");
    // What went back to the model is there to read, and the chart was asked for.
    await expect(transcript.getByTestId("chat-tool-result").first()).toContainText(`Sent to ${PROFILE.name}`);
    await expect(transcript.getByTestId("chat-dataset")).toContainText("Dataset d1");
    await expect(transcript.getByTestId("chat-view")).toContainText("Groceries by month as a bar chart");

    // The panel only links to results; the full view has the pane, and the same conversation.
    await page.getByTestId("chat-results-link").getByRole("button").click();
    await expect(page).toHaveURL(/\/assistant/);
    const view = page.getByTestId("assistant-view");

    // The tool call is collapsed; Enter on its summary opens it.
    const call = view.getByTestId("chat-tool-call").first();
    await expect(call.locator("pre")).toBeHidden();
    await call.locator("summary").focus();
    await page.keyboard.press("Enter");
    await expect(call.locator("pre")).toContainText("expenses:food:groceries");

    const results = page.getByTestId("assistant-results");
    await expect(results).toBeVisible();
    await expect(results.getByTestId("result-tab")).toHaveCount(1);
    const chart = results.getByTestId("dataset-chart");
    await expect(chart).toHaveAttribute("data-kind", "bar");
    await expect(chart.locator("svg").first()).toBeVisible();
    await expect(results.getByTestId("result-provenance")).toContainText("hledger");

    // Show opens the dataset itself, as a table.
    await view.getByTestId("chat-dataset-show").click();
    await expect(results.getByTestId("result-tab")).toHaveCount(2);
    const table = results.getByTestId("dataset-table");
    await expect(table).toBeVisible();
    await expect(table).toContainText("expenses:food:groceries");
    await expect(table.locator("thead")).toContainText("2026-01");
    await expect(results.getByTestId("result-show-table")).toHaveAttribute("aria-pressed", "true");

    // Table → Chart: the controls appear with the kind focused, for the keyboard.
    await results.getByTestId("result-show-chart").click();
    await expect(results.getByTestId("result-show-chart")).toHaveAttribute("aria-pressed", "true");
    await expect(results.getByTestId("result-chart-controls")).toBeVisible();
    await expect(results.getByTestId("result-chart-kind")).toBeFocused();
    await expect(results.getByTestId("dataset-chart")).toBeVisible();
    await expect(results.getByTestId("dataset-table")).toHaveCount(0);

    // …and back.
    await results.getByTestId("result-show-table").click();
    await expect(results.getByTestId("dataset-table")).toBeVisible();
    await expect(results.getByTestId("result-chart-controls")).toHaveCount(0);
});

test("add the coffee: a checked proposal, approved, in the journal, then undone from Changes", async ({page, request}) => {
    await ensureProfile(request);
    const before = journalCopy();
    expect(before).not.toContain("Blue Bottle");

    // On the full view: see the note on `openFullView`.
    const view = await openFullView(page);
    await ask(page, "Please add the coffee from this morning");

    const card = view.getByTestId("proposal-card");
    await expect(card).toHaveCount(1);
    await expect(card).toHaveAttribute("data-state", "pending");
    await expect(card).toContainText("Add the coffee");
    await expect(view.getByTestId("chat-assistant").last()).toContainText("I've proposed the coffee");

    // Every check the engine ran passed, and the diff shows the new lines.
    await expect(card.getByTestId("proposal-check").first()).toBeVisible();
    await expect(card.locator('[data-testid="proposal-check"][data-ok="false"]')).toHaveCount(0);
    await expect(card.getByTestId("proposal-blocked")).toHaveCount(0);
    const added = card.getByTestId("proposal-diff").first().locator('[data-kind="add"]');
    await expect(added.filter({hasText: "Blue Bottle"})).toHaveCount(1);
    await expect(added.filter({hasText: "expenses:food:restaurants"})).toHaveCount(1);
    // Proposing wrote nothing.
    expect(journalCopy()).toBe(before);

    // Approve, from the keyboard.
    const approve = card.getByTestId("proposal-approve");
    await expect(approve).toBeEnabled();
    await approve.focus();
    await page.keyboard.press("Enter");
    await expect(card.getByTestId("proposal-applied")).toBeVisible();
    await expect(card).toHaveAttribute("data-state", "applied");

    const written = journalCopy();
    expect(written).toContain("2026-07-04");
    expect(written).toContain("Blue Bottle | coffee");
    expect(written).toContain("$4.50");

    // The journal shows it.
    await page.goto(`${JOURNAL}&q=Blue+Bottle`);
    await journalReady(page);
    await expect(page.locator("tbody tr[data-txn]").filter({hasText: "Blue Bottle"})).toHaveCount(1);

    // A reload ends the chat, but the books' changes are the engine's: undo from the Changes list.
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await page.keyboard.press("ControlOrMeta+j");
    const panel = page.getByTestId("assistant-panel");
    await expect(panel).toBeVisible();
    await panel.getByTestId("chat-changes-toggle").click();
    const changeset = panel.getByTestId("changeset").filter({hasText: "Add the coffee"});
    await expect(changeset).toHaveCount(1);
    await expect(changeset).toContainText("sample.journal");
    await changeset.getByTestId("changeset-undo").click();
    await expect(changeset).toContainText("Undone");
    await expect(changeset.getByTestId("changeset-undo")).toHaveCount(0);
    await expect(panel.getByTestId("changeset-undo-error")).toHaveCount(0);

    // Back to the bytes it had.
    expect(journalCopy()).toBe(before);
});

test("net worth report: Ledgeline's own report, answered in the panel", async ({page, request}) => {
    await ensureProfile(request);
    await openPanel(page);
    await ask(page, "Give me the net worth report");

    const panel = page.getByTestId("assistant-panel");
    await expect(panel.getByTestId("chat-tool-call").first()).toContainText("Used ledgeline_report");
    await expect(panel.getByTestId("chat-tool-result").first()).toContainText(`Sent to ${PROFILE.name}`);
    await expect(panel.getByTestId("chat-tool-result").first()).not.toContainText("(failed)");
    await expect(panel.getByTestId("chat-assistant").last()).toContainText("That's your net worth over the last six months");

    // Over the journal, Enter on a focused panel control is the control's, not
    // the journal's "Edit transaction" (the panel claims it; AssistantPanel.svelte).
    const call = panel.getByTestId("chat-tool-call").first();
    await expect(call.locator("pre")).toBeHidden();
    await call.locator("summary").focus();
    await page.keyboard.press("Enter");
    await expect(call.locator("pre")).toContainText("net_worth");
    await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("switching the profile starts a new chat on it, asking first, with the last message back in the input", async ({page, request}) => {
    await ensureProfile(request);
    // A second profile, Help only. Saving a profile closes every open chat, so
    // it is made before the page loads, and removed again at the end.
    const HELPER = {id: "scripted-helper", name: "Scripted helper"};
    const put = await request.put(`${AI_API}/api/ai/profiles/${HELPER.id}`, {
        headers: auth,
        data: {profile: {name: HELPER.name, kind: "openai-compatible", url: PROFILE.url, model: PROFILE.model, access: "help"}},
    });
    expect(put.ok(), await put.text()).toBe(true);
    try {
        await openPanel(page);
        const panel = page.getByTestId("assistant-panel");
        const picker = panel.getByTestId("chat-profile");
        await expect(picker).toHaveValue(PROFILE.id);
        await ask(page, "Give me the net worth report");

        await picker.focus();
        await picker.selectOption(HELPER.id);
        const confirm = page.getByTestId("profile-switch-confirm");
        await expect(confirm).toContainText(`Start a new chat on ${HELPER.name}?`);
        await expect(page.getByTestId("profile-switch-ok")).toBeFocused();
        await page.keyboard.press("Enter");

        await expect(confirm).toHaveCount(0);
        await expect(panel.getByTestId("chat-user")).toHaveCount(0);
        await expect(picker).toHaveValue(HELPER.id);
        await expect(panel.locator("header")).toContainText("Help");
        const input = panel.getByTestId("chat-input");
        await expect(input).toHaveValue("Give me the net worth report");
        await expect(input).toBeFocused();
    } finally {
        await request.delete(`${AI_API}/api/ai/profiles/${HELPER.id}`, {headers: auth});
    }
});
