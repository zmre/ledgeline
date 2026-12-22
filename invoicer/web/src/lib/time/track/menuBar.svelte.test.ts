// The menu bar timer's store over a fake engine and fake prefs: whether the
// Timer can be opened here (never asked in the iOS app; a failure is "no"),
// when the tracker panel's first-use card shows (the Timer available, the
// question unanswered once the prefs have been read, time tracking set up,
// and the first open this session that meets all that), its three answers,
// an open answering only an unanswered question, each place's own error,
// and the Timer's key as saved.
import {describe, expect, it, vi} from "vitest";
import {EditorApiError} from "#lib/editorApi.js";
import {fakeTimerApi} from "./fixtures.js";
import {MenuBarTimer, type MenuBarPrefs} from "./menuBar.svelte.js";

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

    it.each([
        ["ask", "on"],
        ["on", "on"],
        ["off", "off"],
    ] as const)("an open from anywhere answers an unanswered question, and keeps an answer: %s stays %s", async (before, after) => {
        for (const from of ["card", "panel", "track", "settings"] as const) {
            const api = fakeTimerApi();
            const prefs = prefsOf({menuBarTimer: before});
            expect(await (await ready(api, prefs)).open(from)).toBe(true);
            expect(api.open).toHaveBeenCalledTimes(1);
            expect(prefs.menuBarTimer).toBe(after);
        }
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

    it("an open with the saved prefs unread writes no answer over the one saved", async () => {
        const prefs = prefsOf({uiPrefsLoaded: false});
        expect(await (await ready(fakeTimerApi(), prefs)).open("panel")).toBe(true);
        expect(prefs.menuBarTimer).toBe("ask");
    });

    it("keeps each place's failure to itself: the card's never shows in Settings, the panel's never on Track", async () => {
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

        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "gone"));
        expect(await store.open("panel")).toBe(false);
        expect(store.errorAt("panel")).toBe("The menu bar timer didn't open. Gone");
        expect(store.errorAt("track")).toBeNull();
        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "late"));
        expect(await store.open("track")).toBe(false);
        expect(store.errorAt("track")).toBe("The menu bar timer didn't open. Late");
        expect(store.errorAt("panel")).toContain("Gone");
        // The panel's goes as the panel opens again; Track's stays for Track.
        store.panelOpened(true);
        expect(store.errorAt("panel")).toBeNull();
        expect(store.errorAt("track")).toContain("Late");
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
