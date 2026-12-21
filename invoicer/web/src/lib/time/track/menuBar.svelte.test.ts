// The menu bar timer's store over a fake engine and fake prefs: whether the
// Timer can be opened here (never asked in the iOS app; a failure is "no"),
// when the tracker panel's first-use card shows (the Timer available, the
// question unanswered once the prefs have loaded, time tracking set up, and
// the first open this session that meets all that), and its three answers.
import {describe, expect, it, vi} from "vitest";
import {EditorApiError} from "#lib/editorApi.js";
import type {TimerApi} from "#lib/time/api/timer.js";
import {MenuBarTimer, type MenuBarPrefs} from "./menuBar.svelte.js";

function fakeTimerApi(available = true) {
    return {
        status: vi.fn(async () => ({available})),
        open: vi.fn(async () => ({books: "/Users/pat/books/books.journal"})),
    } satisfies TimerApi;
}

const prefsOf = (overrides: Partial<MenuBarPrefs> = {}): MenuBarPrefs => ({uiPrefsReady: true, menuBarTimer: "ask", ...overrides});

async function ready(api = fakeTimerApi(), prefs = prefsOf()): Promise<MenuBarTimer> {
    const store = new MenuBarTimer(api, prefs, () => true);
    await store.refresh();
    return store;
}

describe("COMPONENT the menu bar timer's store", () => {
    it("asks the engine whether the Timer can be opened here; a failure means it can't", async () => {
        expect((await ready(fakeTimerApi(true))).available).toBe(true);
        expect((await ready(fakeTimerApi(false))).available).toBe(false);
        const failing = fakeTimerApi();
        failing.status.mockRejectedValueOnce(new Error("offline"));
        const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
        expect((await ready(failing)).available).toBe(false);
        warn.mockRestore();
    });

    it("never asks in the iOS app", async () => {
        const api = fakeTimerApi();
        const store = new MenuBarTimer(api, prefsOf(), () => false);
        await store.refresh();
        expect(api.status).not.toHaveBeenCalled();
        expect(store.available).toBe(false);
    });

    it("offers it on the first open of the panel this session, for as long as that panel is open", async () => {
        const store = await ready();
        expect(store.offered(true)).toBe(false);
        store.panelOpened(true);
        expect(store.offered(true)).toBe(true);
        store.panelClosed();
        expect(store.offered(true)).toBe(false);
        // Unanswered, the next open this session doesn't ask again.
        store.panelOpened(true);
        expect(store.offered(true)).toBe(false);
    });

    it("waits for the first open that can ask: after setup, once the Timer and the prefs are known", async () => {
        const api = fakeTimerApi();
        const prefs = prefsOf({uiPrefsReady: false});
        const store = new MenuBarTimer(api, prefs, () => true);
        // Not known yet, nor set up: these opens don't count.
        store.panelOpened(true);
        await store.refresh();
        store.panelOpened(true);
        (prefs as {uiPrefsReady: boolean}).uiPrefsReady = true;
        store.panelOpened(false);
        expect(store.offered(false)).toBe(false);
        // Setup finished: the next open asks.
        store.panelOpened(true);
        expect(store.offered(true)).toBe(true);
    });

    it("never offers it once answered, or where the Timer isn't", async () => {
        for (const menuBarTimer of ["on", "off"] as const) {
            const store = await ready(fakeTimerApi(), prefsOf({menuBarTimer}));
            store.panelOpened(true);
            expect(store.offered(true)).toBe(false);
        }
        const nowhere = await ready(fakeTimerApi(false));
        nowhere.panelOpened(true);
        expect(nowhere.offered(true)).toBe(false);
    });

    it("Open menu bar timer opens it, then answers on", async () => {
        const api = fakeTimerApi();
        const prefs = prefsOf();
        const store = await ready(api, prefs);
        store.panelOpened(true);
        expect(await store.open()).toBe(true);
        expect(api.open).toHaveBeenCalledTimes(1);
        expect(prefs.menuBarTimer).toBe("on");
        expect(store.offered(true)).toBe(false);
        expect(store.busy).toBe(false);
    });

    it("an open that fails says why, keeps the card and leaves the question open", async () => {
        const api = fakeTimerApi();
        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "Ledgeline Timer didn't open: damaged"));
        const prefs = prefsOf();
        const store = await ready(api, prefs);
        store.panelOpened(true);
        expect(await store.open()).toBe(false);
        expect(store.error).toBe("The menu bar timer didn't open. Ledgeline Timer didn't open: damaged");
        expect(prefs.menuBarTimer).toBe("ask");
        expect(store.offered(true)).toBe(true);
        expect(await store.open()).toBe(true);
        expect(store.error).toBeNull();
    });

    it("Not now hides it for this session only; No thanks answers off", async () => {
        const prefs = prefsOf();
        const store = await ready(fakeTimerApi(), prefs);
        store.panelOpened(true);
        store.later();
        expect(store.offered(true)).toBe(false);
        expect(prefs.menuBarTimer).toBe("ask");
        store.panelOpened(true);
        expect(store.offered(true)).toBe(false);
        // The next session (a fresh store) asks again.
        const next = await ready(fakeTimerApi(), prefs);
        next.panelOpened(true);
        expect(next.offered(true)).toBe(true);
        next.decline();
        expect(prefs.menuBarTimer).toBe("off");
        expect(next.offered(true)).toBe(false);
    });
});
