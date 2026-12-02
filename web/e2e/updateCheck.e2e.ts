// The opt-in update checker (plan 53 WP4) in the browser: consent → Yes →
// the newer-version dialog → Skip; Escape on the consent saves "off"; an
// engine that can't check shows nothing; Settings → General's Check now.
//
// Nothing here reaches GitHub, or even the engine's update routes: both
// `/api/update` and `/api/update/check` are stubbed with `page.route`. So is
// `/api/ui-prefs`, because the e2e engines keep the UI prefs in the browser
// (LEDGELINE_UI_PREFS_IN_BROWSER), which the real engine reports as an engine
// that can't check. The stub answers as an engine that keeps them in its
// files, starting from the real engine's own answer, and records every PATCH
// instead of passing it on, so nothing is written anywhere.

import {expect, test, type Page, type Route} from "@playwright/test";
import {API_TOKEN} from "../playwright.config";

const API_URL = "http://127.0.0.1:5099";
const RELEASE_URL = "https://github.com/zmre/ledgeline/releases/tag/v0.5.0";

type Pref = "ask" | "on" | "off";
interface UpdateBody {
    current: string;
    state: "unavailable" | "idle" | "pending" | "upToDate" | "available" | "failed";
    latest?: string;
    url?: string;
    skipped?: boolean;
    cargo?: boolean;
    error?: string;
}

const IDLE: UpdateBody = {current: "0.4.0", state: "idle"};
const AVAILABLE: UpdateBody = {current: "0.4.0", state: "available", latest: "0.5.0", url: RELEASE_URL, skipped: false, cargo: false};
const UP_TO_DATE: UpdateBody = {current: "0.4.0", state: "upToDate", latest: "0.4.0"};

/** A cross-origin answer the SPA at :4173 may read, preflight included. */
async function fulfill(route: Route, body: unknown, status = 200): Promise<void> {
    const origin = route.request().headers()["origin"] ?? "*";
    const cors = {
        "access-control-allow-origin": origin,
        "access-control-allow-headers": "authorization, content-type, accept",
        "access-control-allow-methods": "GET, POST, PATCH, OPTIONS",
    };
    if (route.request().method() === "OPTIONS") return route.fulfill({status: 204, headers: cors});
    return route.fulfill({status, headers: {...cors, "content-type": "application/json"}, body: JSON.stringify(body)});
}

interface Stubs {
    /** Every PATCH /api/ui-prefs body, in order. */
    patches: Record<string, unknown>[];
    /** Every POST /api/update/check body, in order, with how many PATCHes had landed before it. */
    checks: {body: {manual: boolean}; afterPatches: number}[];
    /** How many times GET /api/update was asked. */
    gets: number;
}

/**
 * Stub the prefs and update routes. `status` is what GET /api/update answers;
 * `checks` are POST /api/update/check's answers, in order (the last repeats).
 */
async function stubEngine(page: Page, options: {pref: Pref; status: UpdateBody; checks?: UpdateBody[]}): Promise<Stubs> {
    const stubs: Stubs = {patches: [], checks: [], gets: 0};
    const prefs: Record<string, unknown> = {checkForUpdates: options.pref, skippedUpdateVersion: null};
    let base: Record<string, unknown> | null = null;
    const answer = () => ({...base, prefs: {...(base?.prefs as Record<string, unknown>), ...prefs}, storage: "files", localKeys: [], issues: []});

    await page.route(`${API_URL}/api/ui-prefs`, async (route) => {
        const method = route.request().method();
        if (method === "OPTIONS") return fulfill(route, null);
        // The real engine's first answer (it carries every other key), with the original request's token.
        if (base === null && method === "GET") base = (await (await route.fetch()).json()) as Record<string, unknown>;
        if (method === "PATCH") {
            const patch = route.request().postDataJSON() as Record<string, unknown>;
            stubs.patches.push(patch);
            Object.assign(prefs, patch);
        }
        return fulfill(route, answer());
    });
    await page.route(`${API_URL}/api/update`, async (route) => {
        if (route.request().method() === "GET") stubs.gets += 1;
        return fulfill(route, options.status);
    });
    const checks = [...(options.checks ?? [options.status])];
    await page.route(`${API_URL}/api/update/check`, async (route) => {
        if (route.request().method() === "OPTIONS") return fulfill(route, null);
        stubs.checks.push({body: route.request().postDataJSON() as {manual: boolean}, afterPatches: stubs.patches.length});
        const next = checks.length > 1 ? checks.shift() : checks[0];
        return fulfill(route, next);
    });
    return stubs;
}

test.beforeEach(async ({page}) => {
    await page.addInitScript(
        ([url, token]) => localStorage.setItem("ledgeline.settings.v1", JSON.stringify({serverUrl: url, serverToken: token})),
        [API_URL, API_TOKEN]
    );
});

test("asks once a ledger is open; Yes saves on, checks, and offers the newer release; Skip remembers it", async ({page}) => {
    const stubs = await stubEngine(page, {pref: "ask", status: IDLE, checks: [AVAILABLE]});
    await page.goto("/");

    const consent = page.getByTestId("update-consent");
    await expect(consent).toBeVisible();
    await expect(consent).toContainText("Check for newer versions on startup?");
    await expect(consent).toContainText("Ledgeline asks GitHub for the latest version number. Nothing about you or your books is sent.");
    await expect(consent).toContainText("You can change this in Settings → General.");
    // Enter is Yes: focus starts there.
    await expect(page.getByTestId("update-consent-yes")).toBeFocused();
    await page.keyboard.press("Enter");

    const dialog = page.getByTestId("update-available");
    await expect(dialog).toBeVisible();
    await expect(consent).toBeHidden();
    await expect(page.getByTestId("update-available-text")).toHaveText(/Ledgeline\s+0\.5\.0 is available\. You have 0\.4\.0\./);
    await expect(page.getByTestId("update-available-open")).toHaveAttribute("href", RELEASE_URL);
    await expect(page.getByTestId("update-available-open")).toBeFocused();
    // "on" was saved BEFORE the first check, which the engine would otherwise refuse.
    expect(stubs.patches).toContainEqual({checkForUpdates: "on"});
    expect(stubs.checks).toHaveLength(1);
    expect(stubs.checks[0].body).toEqual({manual: false});
    expect(stubs.checks[0].afterPatches).toBeGreaterThan(stubs.patches.findIndex((p) => p.checkForUpdates === "on"));

    await page.getByTestId("update-available-skip").click();
    await expect(dialog).toBeHidden();
    await expect.poll(() => stubs.patches).toContainEqual({skippedUpdateVersion: "0.5.0"});
});

test("Escape on the consent is No: it saves off and checks nothing", async ({page}) => {
    const stubs = await stubEngine(page, {pref: "ask", status: IDLE});
    await page.goto("/");

    await expect(page.getByTestId("update-consent")).toBeVisible();
    await page.keyboard.press("Escape");

    await expect(page.getByTestId("update-consent")).toBeHidden();
    await expect.poll(() => stubs.patches).toContainEqual({checkForUpdates: "off"});
    expect(stubs.checks).toHaveLength(0);
});

test("an engine that can't check (nix) shows nothing, and Settings has no General tab", async ({page}) => {
    const stubs = await stubEngine(page, {pref: "ask", status: {current: "0.4.0", state: "unavailable"}});
    await page.goto("/");

    await expect.poll(() => stubs.gets).toBeGreaterThan(0);
    // The journal is on screen, so the consent would have shown by now.
    await expect(page.getByTestId("app-header")).toBeVisible();
    await expect(page.getByTestId("update-consent")).toHaveCount(0);
    await expect(page.getByTestId("update-available")).toHaveCount(0);

    await page.goto("/settings");
    await expect(page.getByRole("tab", {name: "Journal"})).toBeVisible();
    await expect(page.getByRole("tab", {name: "General"})).toHaveCount(0);
});

test("Settings → General: the toggle saves on/off and Check now says the result inline", async ({page}) => {
    const stubs = await stubEngine(page, {pref: "off", status: IDLE, checks: [UP_TO_DATE, AVAILABLE]});
    await page.goto("/settings?tab=general");

    const general = page.getByTestId("settings-general");
    await expect(general).toBeVisible();
    const toggle = general.getByTestId("update-check-toggle");
    await expect(toggle).not.toBeChecked();

    await general.getByTestId("update-check-now").click();
    await expect(general.getByTestId("update-check-result")).toHaveText("You're up to date (0.4.0).");
    expect(stubs.checks[0].body).toEqual({manual: true});

    await general.getByTestId("update-check-now").click();
    await expect(general.getByTestId("update-check-result")).toContainText("0.5.0 is available");
    await expect(general.getByRole("link", {name: /Open download page/})).toHaveAttribute("href", RELEASE_URL);
    // Said inline, so no dialog on top of it.
    await expect(page.getByTestId("update-available")).toHaveCount(0);

    await toggle.check();
    await expect.poll(() => stubs.patches).toContainEqual({checkForUpdates: "on"});
    await toggle.uncheck();
    await expect.poll(() => stubs.patches).toContainEqual({checkForUpdates: "off"});
});
