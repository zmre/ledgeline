// The menu bar timer's store over a fake engine and fake prefs: whether the
// Timer can be opened here (never asked in the iOS app; a failure is "no"),
// when the tracker panel's first-use card shows (the Timer available, the
// question unanswered once the prefs have been read, time tracking set up,
// and the first open this session that meets all that), its three answers,
// each place's own error, and the Timer's key as saved.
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

const prefsOf = (overrides: Partial<MenuBarPrefs> = {}): MenuBarPrefs => ({uiPrefsLoaded: true, menuBarTimer: "ask", timerHotkey: null, ...overrides});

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
        const prefs = prefsOf({uiPrefsLoaded: false});
        const store = new MenuBarTimer(api, prefs, () => true);
        // Not known yet, nor set up: these opens don't count.
        store.panelOpened(true);
        await store.refresh();
        store.panelOpened(true);
        (prefs as {uiPrefsLoaded: boolean}).uiPrefsLoaded = true;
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
        expect(await store.open("card")).toBe(true);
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
        expect(await store.open("card")).toBe(false);
        expect(store.errorAt("card")).toBe("The menu bar timer didn't open. Ledgeline Timer didn't open: damaged");
        expect(prefs.menuBarTimer).toBe("ask");
        expect(store.offered(true)).toBe(true);
        expect(await store.open("card")).toBe(true);
        expect(store.errorAt("card")).toBeNull();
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

    it("never asks when the saved prefs couldn't be read", async () => {
        const store = await ready(fakeTimerApi(), prefsOf({uiPrefsLoaded: false}));
        store.panelOpened(true);
        expect(store.offered(true)).toBe(false);
    });

    it("keeps each place's failure to itself: the card's never shows in Settings", async () => {
        const api = fakeTimerApi();
        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "Ledgeline Timer didn't open: damaged"));
        const store = await ready(api);
        store.panelOpened(true);
        expect(await store.open("card")).toBe(false);
        expect(store.errorAt("card")).toContain("damaged");
        expect(store.errorAt("settings")).toBeNull();
        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "busy"));
        expect(await store.open("settings")).toBe(false);
        expect(store.errorAt("settings")).toBe("The menu bar timer didn't open. Busy");
        expect(store.errorAt("card")).toContain("damaged");
        store.clearError("settings");
        expect(store.errorAt("settings")).toBeNull();
    });

    it("stops offering an open the engine says can't work here, keeping the card to say why", async () => {
        const api = fakeTimerApi();
        api.open.mockRejectedValueOnce(
            new EditorApiError(409, "timer-unavailable", "The menu bar timer comes with the Invoicer's macOS app, and isn't available here")
        );
        const prefs = prefsOf();
        const store = await ready(api, prefs);
        store.panelOpened(true);
        expect(await store.open("card")).toBe(false);
        expect(store.available).toBe(false);
        expect(store.errorAt("card")).toContain("isn't available here");
        // Still up, to say why (its Open goes: LampPanel), until answered or closed.
        expect(store.offered(true)).toBe(true);
        store.panelClosed();
        store.panelOpened(true);
        expect(store.offered(true)).toBe(false);
        expect(prefs.menuBarTimer).toBe("ask");
    });

    it("names the Timer's key as saved, its default when none is", async () => {
        expect((await ready()).hotkey).toBe("⌃⌥⌘T");
        expect((await ready(fakeTimerApi(), prefsOf({timerHotkey: "ctrl+shift+cmd+space"}))).hotkey).toBe("⌃⇧⌘Space");
    });
});
