// The pictures in docs/assistant/: the chat, its results and a proposal. The model is the
// script in assistant-script.json; the tools it calls, the checks and the
// figures are the real ones, over the sample journal. Nothing is approved.
import type {APIRequestContext, Page} from "@playwright/test";
import {DOCS_ENGINES, DOCS_TOKEN} from "../playwright.docs.config";
import {expect, shot, test} from "./harness";

const SECTION = "assistant";
const API = `http://127.0.0.1:${DOCS_ENGINES.assistant}/api/ai`;
const PROFILE = {name: "Qwen on this Mac", kind: "openai-compatible", url: "http://127.0.0.1:8080/v1", model: "qwen-35b-a3b", access: "propose"};

// One engine, one profile, and saved reports that one test makes and shows.
test.describe.configure({mode: "serial"});
test.use({journal: "assistant"});

async function ensureProfile(request: APIRequestContext): Promise<void> {
    const headers = {Authorization: `Bearer ${DOCS_TOKEN}`};
    const config = (await (await request.get(`${API}/config`, {headers})).json()) as {profiles: {id: string}[]};
    if (config.profiles.some((p) => p.id === "local")) return;
    expect((await request.put(`${API}/profiles/local`, {headers, data: {profile: PROFILE}})).ok()).toBe(true);
    expect((await request.put(`${API}/default`, {headers, data: {id: "local"}})).ok()).toBe(true);
}

async function ask(page: Page, text: string): Promise<void> {
    await expect(page.getByTestId("chat-input")).toBeFocused();
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("chat-user").last()).toHaveText(text);
    await expect(page.getByTestId("chat-busy")).toHaveCount(0, {timeout: 30_000});
    await expect(page.getByTestId("chat-error")).toHaveCount(0);
}

async function fullView(page: Page): Promise<void> {
    await page.goto("/");
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await expect(page.locator("tbody tr[data-txn]").first()).toBeVisible();
    await page.keyboard.press("g");
    await page.keyboard.press("a");
    await expect(page.getByTestId("assistant-view")).toBeVisible();
}

test.beforeEach(async ({request}) => ensureProfile(request));

test("settings", async ({page}) => {
    await page.goto("/settings?tab=assistant");
    await expect(page.getByTestId("ai-profile")).toHaveCount(1);
    await shot(page, SECTION, "settings", {clip: {x: 0, y: 0, width: 1280, height: 450}});
});

test("panel beside a report", async ({page}) => {
    await page.goto("/reports?tab=nw");
    await expect(page.getByTestId("commodities")).toBeVisible();
    await expect(page.getByTestId("assistant-button")).toBeVisible();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(page.getByTestId("assistant-panel")).toBeVisible();
    await ask(page, "How has my net worth changed this year?");
    await shot(page, SECTION, "panel");
});

test("a chart, then saved reports", async ({page}) => {
    await fullView(page);
    await ask(page, "How much are we spending on groceries and eating out each month, January to May?");
    const results = page.getByTestId("assistant-results");
    await expect(results.getByTestId("dataset-chart").locator("svg").first()).toBeVisible();
    await page.waitForTimeout(800); // the chart animates in
    await shot(page, SECTION, "chart");

    await results.getByTestId("result-save").click();
    await results.getByTestId("result-save-name").fill("Food by month");
    await results.getByTestId("result-save-confirm").click();
    // The list shows with no result open: come back to the view.
    await fullView(page);
    const saved = page.getByTestId("saved-report");
    await expect(saved).toHaveCount(1);
    await shot(page, SECTION, "saved-reports", {clip: [page.getByRole("heading", {name: "Saved reports"}), saved], padding: 14});
});

test("a proposal", async ({page}) => {
    await page.setViewportSize({width: 1280, height: 1100});
    await fullView(page);
    await ask(page, "Add this morning's coffee: $6.75 at Blue Bottle, on the Visa");
    const card = page.getByTestId("proposal-card");
    await expect(card).toHaveAttribute("data-state", "pending");
    await expect(card.getByTestId("proposal-approve")).toBeEnabled();
    await shot(page, SECTION, "proposal");
});
