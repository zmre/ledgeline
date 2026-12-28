// The update check in Reporter: the shared question and Settings → General's
// "Updates", over the two global keys Ledgeline and the Invoicer read too.
// `fetch` is a stand-in, so nothing here reaches an engine or GitHub.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import UpdatePrompts from "#ui/update/UpdatePrompts.svelte";
import {app} from "#lib/app.svelte.js";
import {uiPrefs} from "#lib/uiPrefs.svelte.js";
import {updates} from "#lib/update.svelte.js";
import UpdatesSettings from "./UpdatesSettings.svelte";

const AVAILABLE = {
    current: "0.5.1",
    state: "available",
    latest: "0.6.0",
    url: "https://github.com/zmre/ledgeline/releases/tag/v0.6.0",
    skipped: false,
    cargo: true,
};

/** The engine: its saved prefs, its update status, and each request's `METHOD path body`. */
let saved: Record<string, unknown>;
let status: Record<string, unknown>;
let refuseSaves: boolean;
let calls: string[];

const json = (body: unknown, code = 200): Response => new Response(JSON.stringify(body), {status: code});

async function engine(url: string, init?: RequestInit): Promise<Response> {
    const method = init?.method ?? "GET";
    const body = typeof init?.body === "string" ? init.body : "";
    calls.push(`${method} ${url} ${body}`.trim());
    if (url === "/api/ui-prefs") {
        if (method === "PATCH") {
            if (refuseSaves) return json({error: "no"}, 500);
            saved = {...saved, ...(JSON.parse(body) as Record<string, unknown>)};
        }
        return json({prefs: saved, localKeys: []});
    }
    if (url === "/api/update/check") status = AVAILABLE;
    return url.startsWith("/api/update") ? json(status) : json({error: "no such route"}, 404);
}

async function settle(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 0));
    await tick();
}

beforeEach(async () => {
    vi.stubGlobal("fetch", vi.fn(engine));
    saved = {checkForUpdates: "ask", skippedUpdateVersion: null};
    status = {current: "0.5.1", state: "idle", latest: null, url: null, skipped: false, cargo: false};
    refuseSaves = false;
    calls = [];
    app.notice = null;
    updates.dismissed = false;
    updates.outcome = null;
    await uiPrefs.load();
    await updates.refresh();
    calls = [];
});
afterEach(() => vi.unstubAllGlobals());

const prompts = (): unknown => render(UpdatePrompts, {checker: updates, ledgerOpen: true, settingsPlace: "Settings → General"});

describe("the update check", () => {
    it("asks once, saves a yes to the shared key, then checks and names Reporter", async () => {
        prompts();
        await settle();
        expect(screen.getByTestId("update-consent").textContent).toContain("Ledgeline Reporter asks GitHub for the latest version number.");
        await fireEvent.click(screen.getByTestId("update-consent-yes"));
        await settle();
        await settle();
        expect(calls).toEqual(['PATCH /api/ui-prefs {"checkForUpdates":"on"}', 'POST /api/update/check {"manual":false}']);
        expect(screen.queryByTestId("update-consent")).toBeNull();
        expect(screen.getByTestId("update-available-text").textContent).toMatch(/Ledgeline Reporter\s+0\.6\.0 is available\. You have 0\.5\.1\./);
        expect(screen.getByTestId("update-available-cargo").textContent).toContain("cargo install ledgeline-reporter --locked");

        await fireEvent.click(screen.getByTestId("update-available-skip"));
        await settle();
        expect(calls.at(-1)).toBe('PATCH /api/ui-prefs {"skippedUpdateVersion":"0.6.0"}');
        expect(screen.queryByTestId("update-available")).toBeNull();
    });

    it("doesn't ask when another app has the answer", async () => {
        saved = {checkForUpdates: "off", skippedUpdateVersion: null};
        await uiPrefs.load();
        prompts();
        await settle();
        expect(screen.queryByTestId("update-consent")).toBeNull();
    });

    it("says when the answer wasn't saved, and doesn't ask again at once", async () => {
        refuseSaves = true;
        prompts();
        await settle();
        await fireEvent.click(screen.getByTestId("update-consent-no"));
        await settle();
        expect(app.notice).toEqual({kind: "error", text: "The setting wasn't saved: PATCH /api/ui-prefs: HTTP 500"});
        expect(screen.queryByTestId("update-consent")).toBeNull();
    });
});

describe("Settings' Updates", () => {
    it("turns the startup check on and off, and checks now without it", async () => {
        render(UpdatesSettings);
        await settle();
        expect(screen.getByTestId("updates-settings-section").querySelector("h3")?.textContent).toBe("Updates");
        const toggle = screen.getByTestId<HTMLInputElement>("update-check-toggle");
        expect(toggle.checked).toBe(false);

        await fireEvent.click(screen.getByTestId("update-check-now"));
        await settle();
        expect(calls).toEqual(['POST /api/update/check {"manual":true}']);
        expect(screen.getByTestId("update-check-result").textContent).toContain("0.6.0 is available");

        await fireEvent.click(toggle);
        await settle();
        expect(calls.at(-1)).toBe('PATCH /api/ui-prefs {"checkForUpdates":"on"}');
        expect(toggle.checked).toBe(true);
    });

    it("hides where this copy never checks", async () => {
        status = {current: "0.5.1", state: "unavailable"};
        await updates.refresh();
        render(UpdatesSettings);
        await settle();
        expect(screen.queryByTestId("updates-settings-section")).toBeNull();
    });
});
