// The lamp's tracker panel, opened from the lamp over a fake API: a click or
// `T` opens it (a labelled dialog, focus on the running slot), `T`, Escape
// or a click outside closes it with focus back on the lamp; the ten slots
// with today's totals; a digit or a click toggles a slot, j/k (↓/↑) move
// between them, 0 picks another account (slot 0 reads Other…, the account it
// remembers beside it and first in the search), an empty slot sends you to
// Track's picker; +/- move the running
// start; `n` writes the running line's note; New → Start timer…'s request
// opens the account search; before setup it points to Track's setup. On the
// macOS desktop app's first use, a card offers the menu bar timer; wherever
// the Timer can open, the foot's Menu bar timer and `m` open it, the panel
// closing as the Timer's own takes over, and a failure says why in the
// panel (in the card while it shows).
import {cleanup, fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {EditorApiError} from "#lib/editorApi.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import type {TrackState} from "#lib/time/types.js";
import {UiPrefs, type UiPrefsApi} from "#lib/uiPrefs.svelte.js";
import {fakeApi, fakeTimerApi, running, trackState, withOther} from "./fixtures.js";
import {MenuBarTimer} from "./menuBar.svelte.js";
import TimeLamp from "./TimeLamp.svelte";
import TimerButton from "./TimerButton.svelte";
import {TrackerPanel} from "./panel.svelte.js";
import {Tracker} from "./tracker.svelte.js";

async function mount(state: TrackState = trackState()) {
    const api = fakeApi(() => state);
    const tracker = new Tracker(api, () => 1_000_000);
    await tracker.refresh();
    const onPick = vi.fn();
    render(TimeLamp, {tracker, trackHref: "/app/time/track", onPick, mac: true});
    return {api, tracker, onPick};
}

const lampButton = (): HTMLElement => within(screen.getByTestId("time-lamp")).getAllByRole("button")[0];
const panel = (): HTMLElement | null => screen.queryByTestId("time-lamp-panel");

async function settle(): Promise<void> {
    await new Promise((done) => setTimeout(done, 0));
}

describe("COMPONENT the lamp's tracker panel", () => {
    listenForKeys();

    it("opens on a click as a labelled dialog, focus on the running slot; Escape closes, focus back on the lamp", async () => {
        await mount(running(trackState(), 2, 600));
        await fireEvent.click(lampButton());
        const dialog = screen.getByRole("dialog", {name: "Time tracker"});
        expect(dialog).toBe(panel());
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2"));
        await press("Escape", document.activeElement as HTMLElement);
        await settle();
        expect(panel()).toBeNull();
        expect(document.activeElement).toBe(lampButton());
        expect(lampButton().getAttribute("aria-expanded")).toBe("false");
    });

    it("T opens and closes it from anywhere; a click outside closes it, a click on the lamp doesn't reopen it", async () => {
        await mount();
        await press("T");
        expect(panel()).not.toBeNull();
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1"));
        await press("T", document.activeElement as HTMLElement);
        await settle();
        expect(panel()).toBeNull();
        expect(document.activeElement).toBe(lampButton());

        await press("T");
        await fireEvent.pointerDown(document.body);
        await settle();
        expect(panel()).toBeNull();

        await fireEvent.click(lampButton());
        expect(panel()).not.toBeNull();
        await fireEvent.pointerDown(lampButton());
        await fireEvent.click(lampButton());
        await settle();
        expect(panel()).toBeNull();
    });

    it("shows the ten slots with their digit, name and today's total", async () => {
        await mount(running(trackState(), 2, 600));
        await press("T");
        const slots = within(screen.getByTestId("time-lamp-slots")).getAllByRole("button");
        expect(slots.map((b) => b.dataset.testid)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 0].map((k) => `time-lamp-slot-${k}`));
        expect(screen.getByTestId("time-lamp-slot-2").getAttribute("aria-label")).toBe("Slot 2: Acme Corp · advisory, running, 1h 10m today");
        expect(screen.getByTestId("time-lamp-slot-2").getAttribute("aria-pressed")).toBe("true");
        expect(screen.getByTestId("time-lamp-slot-4-today").textContent?.trim()).toBe("15m");
        expect(screen.getByTestId("time-lamp-slot-5").textContent).toContain("Empty pin");
        expect(screen.getByTestId("time-lamp-panel-today").textContent).toContain("1h 25m");
        expect(screen.getByTestId("time-lamp-panel-running").textContent).toContain("since 14:05");
        // The running line's figure: the account's time today, as the lamp counts it.
        expect(screen.getByTestId("time-lamp-panel-figure").textContent).toBe("1h 10m");
    });

    it("counts the running line's figure as Settings chooses", async () => {
        const {tracker} = await mount(running(trackState(), 2, 600));
        tracker.runningShows = "session";
        await press("T");
        expect(screen.getByTestId("time-lamp-panel-figure").textContent).toBe("10m");
    });

    it("a digit toggles its slot while it is open, and only then", async () => {
        const {api} = await mount();
        await press("3");
        expect(api.toggle).not.toHaveBeenCalled();
        await press("T");
        await press("3", document.activeElement as HTMLElement);
        expect(screen.getByTestId("time-lamp-slot-3").getAttribute("aria-pressed")).toBe("true");
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({slot: 3}));
    });

    it("a click on the running slot stops it", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("T");
        await fireEvent.click(screen.getByTestId("time-lamp-slot-2"));
        expect(screen.getByTestId("time-lamp-slot-2").getAttribute("aria-pressed")).toBe("false");
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({slot: 2}));
    });

    it("Stop stops the running timer", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("T");
        await fireEvent.click(screen.getByTestId("time-lamp-stop"));
        await vi.waitFor(() => expect(api.stop).toHaveBeenCalledTimes(1));
        expect(api.stop).toHaveBeenCalledWith({});
    });

    it("+/- and the step buttons move the running start", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("T");
        await press("+", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(api.adjust).toHaveBeenCalledWith({account: "clients:acme:advisory"}, 5));
        await fireEvent.click(screen.getByTestId("time-lamp-minus"));
        await vi.waitFor(() => expect(api.adjust).toHaveBeenCalledWith({account: "clients:acme:advisory"}, -5));
    });

    it("n writes the running line's note; Escape in the note cancels only the note", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("T");
        await press("n", document.activeElement as HTMLElement);
        const input = screen.getByTestId("time-note-input") as HTMLInputElement;
        expect(document.activeElement).toBe(input);
        expect(input.value).toBe("call with Fred about the K-1");
        await press("Escape", input);
        await settle();
        expect(screen.queryByTestId("time-note")).toBeNull();
        expect(panel()).not.toBeNull();
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-note-open"));

        await fireEvent.click(screen.getByTestId("time-lamp-note-open"));
        const again = screen.getByTestId("time-note-input");
        await fireEvent.input(again, {target: {value: "K-1 follow-up"}});
        await press("Enter", again);
        await vi.waitFor(() => expect(api.note).toHaveBeenCalledWith({account: "clients:acme:advisory"}, "K-1 follow-up"));
        await vi.waitFor(() => expect(screen.queryByTestId("time-note")).toBeNull());
    });

    it("n opens on the running account's note today even when no slot holds the account", async () => {
        const state = running(trackState(), 2, 600);
        const slotless: TrackState = {
            ...state,
            slots: trackState().slots,
            running: state.running && {...state.running, account: "internal:training", label: "Internal · training", slot: null, note: "onboarding deck"},
        };
        await mount(slotless);
        await press("T");
        await press("n", document.activeElement as HTMLElement);
        expect((screen.getByTestId("time-note-input") as HTMLInputElement).value).toBe("onboarding deck");
    });

    it("0 picks another account and starts it; the picker's Escape leaves the panel open", async () => {
        const {api} = await mount();
        await press("T");
        await press("0", document.activeElement as HTMLElement);
        const picker = await screen.findByTestId("time-picker");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        await press("Escape", within(picker).getByTestId("time-picker-input"));
        await settle();
        expect(screen.queryByTestId("time-picker")).toBeNull();
        expect(panel()).not.toBeNull();

        await fireEvent.click(screen.getByTestId("time-lamp-slot-0"));
        const reopened = await screen.findByTestId("time-picker");
        await fireEvent.input(within(reopened).getByTestId("time-picker-input"), {target: {value: "initech"}});
        await fireEvent.click(within(reopened).getAllByTestId("time-picker-option")[0]);
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "clients:initech:discovery"}));
        expect(screen.queryByTestId("time-picker")).toBeNull();
    });

    it("j/k and ↓/↑ move the focus between the slots, and a digit still toggles", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("T");
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2"));
        await press("j", document.activeElement as HTMLElement);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-3"));
        await press("ArrowDown", document.activeElement as HTMLElement);
        await press("k", document.activeElement as HTMLElement);
        await press("k", document.activeElement as HTMLElement);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2"));
        await press("ArrowUp", document.activeElement as HTMLElement);
        await press("k", document.activeElement as HTMLElement);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1"));
        // From a button outside the slots, back to the running one.
        await press("j", screen.getByTestId("time-lamp-stop"));
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2"));
        await press("4", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({slot: 4}));
    });

    it("slot 0 reads Other… with the account it remembers; a click opens the search on it, and Enter toggles it", async () => {
        const {api} = await mount(withOther());
        await press("T");
        const other = screen.getByTestId("time-lamp-slot-0");
        expect(other.textContent).toContain("Other…");
        expect(screen.getByTestId("time-lamp-slot-0-remembered").textContent).toBe("Initech · discovery");
        expect(screen.getByTestId("time-lamp-slot-0-today").textContent?.trim()).toBe("20m");
        await fireEvent.click(other);
        const picker = await screen.findByTestId("time-picker");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        const first = within(picker).getAllByRole("option")[0];
        expect(first.getAttribute("aria-selected")).toBe("true");
        expect(first.textContent).toContain("current");
        expect(api.toggle).not.toHaveBeenCalled();
        await fireEvent.keyDown(within(picker).getByTestId("time-picker-input"), {key: "Enter"});
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "clients:initech:discovery"}));
    });

    it("New → Start timer…'s request opens it on the account search, from slot 0, at the lamp", async () => {
        const api = fakeApi(() => trackState());
        const tracker = new Tracker(api, () => 1_000_000);
        await tracker.refresh();
        const shared = new TrackerPanel();
        render(TimeLamp, {tracker, trackHref: "/app/time/track", mac: true, panel: shared});
        shared.open("lamp", {search: true});
        const picker = await screen.findByTestId("time-picker");
        expect(panel()?.dataset.placement).toBe("lamp");
        expect(lampButton().getAttribute("aria-expanded")).toBe("true");
        await fireEvent.input(within(picker).getByTestId("time-picker-input"), {target: {value: "initech"}});
        await fireEvent.click(within(picker).getAllByTestId("time-picker-option")[0]);
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "clients:initech:discovery"}));
        expect(screen.queryByTestId("time-picker")).toBeNull();
        expect(panel()).not.toBeNull();
    });

    it("says No active timer while nothing runs", async () => {
        await mount();
        await press("T");
        expect(screen.getByTestId("time-lamp-panel-running").textContent).toContain("No active timer.");
    });

    it("an empty slot sends you to Track's picker for it and closes", async () => {
        const {api, onPick} = await mount();
        await press("T");
        await press("5", document.activeElement as HTMLElement);
        expect(onPick).toHaveBeenCalledWith(5);
        expect(api.toggle).not.toHaveBeenCalled();
        await settle();
        expect(panel()).toBeNull();
    });

    it("Open Track links to the full page", async () => {
        await mount();
        await press("T");
        expect(screen.getByTestId("time-lamp-open-track").getAttribute("href")).toBe("/app/time/track");
    });

    it("before setup, points to Track's setup and ignores the digits", async () => {
        const {api} = await mount(trackState({configured: false}));
        await press("T");
        const link = screen.getByTestId("time-lamp-panel-setup");
        expect(link.getAttribute("href")).toBe("/app/time/track");
        expect(document.activeElement).toBe(link);
        expect(screen.queryByTestId("time-lamp-slots")).toBeNull();
        await press("1", link);
        expect(api.toggle).not.toHaveBeenCalled();
    });
});

describe("COMPONENT the tracker panel's menu bar timer", () => {
    listenForKeys();

    /** The saved prefs over a fake engine that records each save. */
    async function savedPrefs(prefs: Record<string, unknown> = {}): Promise<{uiPrefs: UiPrefs; patch: ReturnType<typeof vi.fn>}> {
        const patch = vi.fn();
        const api: UiPrefsApi = {
            load: () => Promise.resolve({prefs, storage: "files", localKeys: []}),
            patch: (values) => {
                patch(values);
                return Promise.resolve({prefs: {...prefs, ...values}, storage: "files", localKeys: []});
            },
            pin: () => Promise.resolve({prefs, storage: "files", localKeys: []}),
            beacon: vi.fn(),
        };
        const uiPrefs = new UiPrefs(api, 0);
        await uiPrefs.load();
        return {uiPrefs, patch};
    }

    async function mountWithMenuBar(options: {state?: TrackState; available?: boolean; prefs?: Record<string, unknown>} = {}) {
        const {uiPrefs, patch} = await savedPrefs(options.prefs);
        const timerApi = fakeTimerApi(options.available ?? true);
        const menuBar = new MenuBarTimer(timerApi, uiPrefs, () => true);
        await menuBar.refresh();
        const api = fakeApi(() => options.state ?? trackState());
        const tracker = new Tracker(api, () => 1_000_000);
        await tracker.refresh();
        const panel = new TrackerPanel();
        render(TimeLamp, {tracker, trackHref: "/app/time/track", mac: true, panel, menuBar});
        return {menuBar, timerApi, uiPrefs, patch, panel};
    }

    const card = (): HTMLElement | null => screen.queryByTestId("time-menubar-offer");

    it("on the first open, asks above the running line without taking the focus; Open opens it, answers on and hands over to the Timer's panel", async () => {
        const {timerApi, patch, uiPrefs} = await mountWithMenuBar();
        await press("T");
        const offer = card();
        expect(offer).not.toBeNull();
        expect(offer?.textContent).toContain("Keep the timer in the menu bar?");
        expect(offer?.textContent).toContain("It keeps running when the Invoicer is closed, and ⌃⌥⌘T opens it from any app.");
        expect(screen.getByRole("region", {name: "Keep the timer in the menu bar?"})).toBe(offer);
        const buttons = within(offer as HTMLElement).getAllByRole("button");
        expect(buttons.map((b) => b.textContent?.replace(/\s+/g, " ").trim())).toEqual(["Open menu bar timer m", "Not now l", "No thanks x"]);
        for (const button of buttons) expect(button.tabIndex).toBe(0);
        expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1"));
        // The dialog's description is the card's question, keys and all, while it shows.
        const description = document.getElementById(panel()?.getAttribute("aria-describedby") ?? "");
        expect(offer?.contains(description)).toBe(true);
        expect(description?.textContent).toContain("Keep the timer in the menu bar?");
        expect(description?.textContent).toContain("Press m to open it, l for not now, or x for no thanks.");

        await fireEvent.click(screen.getByTestId("time-menubar-open"));
        await vi.waitFor(() => expect(timerApi.open).toHaveBeenCalledTimes(1));
        await vi.waitFor(() => expect(panel()).toBeNull());
        expect(uiPrefs.menuBarTimer).toBe("on");
        expect(patch).toHaveBeenCalledWith({menuBarTimer: "on"});
        expect(document.activeElement).toBe(lampButton());
        // Answered, the next open doesn't ask.
        await press("T");
        expect(card()).toBeNull();
    });

    it("answers from the keyboard while it shows: m opens, l is not now, x is no thanks; the digits still work", async () => {
        const opened = await mountWithMenuBar();
        await press("T");
        await press("m", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(opened.timerApi.open).toHaveBeenCalledTimes(1));
        await vi.waitFor(() => expect(panel()).toBeNull());
        expect(opened.uiPrefs.menuBarTimer).toBe("on");
        // Closed, the panel's keys are nothing again.
        await press("m", document.activeElement as HTMLElement);
        expect(opened.timerApi.open).toHaveBeenCalledTimes(1);
        cleanup();

        const declined = await mountWithMenuBar();
        await press("T");
        await press("3", document.activeElement as HTMLElement);
        expect(screen.getByTestId("time-lamp-slot-3").getAttribute("aria-pressed")).toBe("true");
        expect(card()).not.toBeNull();
        await press("x", document.activeElement as HTMLElement);
        expect(card()).toBeNull();
        expect(declined.patch).toHaveBeenCalledWith({menuBarTimer: "off"});
        cleanup();

        const later = await mountWithMenuBar();
        await press("T");
        await press("l", document.activeElement as HTMLElement);
        expect(card()).toBeNull();
        expect(later.patch).not.toHaveBeenCalled();
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-1")));
    });

    it("names the Timer's key as saved", async () => {
        await mountWithMenuBar({prefs: {timer: {hotkey: "ctrl+shift+cmd+space"}}});
        await press("T");
        expect(card()?.textContent).toContain("and ⌃⇧⌘Space opens it from any app.");
    });

    it("an open the engine says can't work here drops Open (and m), and says why", async () => {
        const {timerApi} = await mountWithMenuBar();
        timerApi.open.mockRejectedValueOnce(
            new EditorApiError(409, "timer-unavailable", "The menu bar timer comes with the Invoicer's macOS app, and isn't available here")
        );
        await press("T");
        await press("m", document.activeElement as HTMLElement);
        expect((await screen.findByTestId("time-menubar-error")).textContent).toContain("isn't available here");
        expect(screen.queryByTestId("time-menubar-open")).toBeNull();
        expect(screen.queryByTestId("time-lamp-open-menubar")).toBeNull();
        expect(screen.queryByTestId("time-lamp-menubar-error")).toBeNull();
        expect(screen.getByTestId("time-menubar-later")).toBeTruthy();
        await press("m", document.activeElement as HTMLElement);
        expect(timerApi.open).toHaveBeenCalledTimes(1);
    });

    it("Not now hides it for this session, saving nothing; the focus goes back to the slots", async () => {
        const {patch} = await mountWithMenuBar({state: running(trackState(), 2, 600)});
        await press("T");
        await fireEvent.click(screen.getByTestId("time-menubar-later"));
        expect(card()).toBeNull();
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("time-lamp-slot-2")));
        await press("Escape", document.activeElement as HTMLElement);
        await settle();
        await press("T");
        expect(panel()).not.toBeNull();
        expect(card()).toBeNull();
        expect(patch).not.toHaveBeenCalled();
    });

    it("No thanks answers off", async () => {
        const {uiPrefs, patch} = await mountWithMenuBar();
        await press("T");
        await fireEvent.click(screen.getByTestId("time-menubar-decline"));
        expect(card()).toBeNull();
        expect(uiPrefs.menuBarTimer).toBe("off");
        expect(patch).toHaveBeenCalledWith({menuBarTimer: "off"});
    });

    it("asks once a session: closed unanswered, the next open doesn't ask, at the lamp or at the timer button", async () => {
        const {menuBar, panel: shared} = await mountWithMenuBar();
        await press("T");
        expect(card()).not.toBeNull();
        await press("Escape", document.activeElement as HTMLElement);
        await settle();
        expect(card()).toBeNull();
        await press("T");
        expect(card()).toBeNull();
        await press("T", document.activeElement as HTMLElement);
        await settle();
        const tracker = new Tracker(fakeApi(), () => 1_000_000);
        await tracker.refresh();
        render(TimerButton, {tracker, trackHref: "/app/time/track", panel: shared, menuBar});
        await fireEvent.click(screen.getByTestId("timer-button"));
        expect(panel()).not.toBeNull();
        expect(card()).toBeNull();
    });

    it("an open that fails says why and keeps the card", async () => {
        const {timerApi, uiPrefs} = await mountWithMenuBar();
        timerApi.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "Ledgeline Timer didn't open: damaged"));
        await press("T");
        await fireEvent.click(screen.getByTestId("time-menubar-open"));
        expect((await screen.findByTestId("time-menubar-error")).textContent).toBe("The menu bar timer didn't open. Ledgeline Timer didn't open: damaged");
        expect(card()).not.toBeNull();
        expect(panel()).not.toBeNull();
        expect(screen.queryByTestId("time-lamp-menubar-error")).toBeNull();
        expect(uiPrefs.menuBarTimer).toBe("ask");
    });

    it.each([
        ["where the Timer isn't (Windows, Linux, iOS, a browser on --server)", {available: false}],
        ["before time tracking is set up", {state: trackState({configured: false})}],
        ["once answered No thanks", {prefs: {menuBarTimer: "off"}}],
        ["once the Timer was opened", {prefs: {menuBarTimer: "on"}}],
    ] as const)("never asks %s", async (_case, options) => {
        await mountWithMenuBar(options);
        await press("T");
        expect(panel()).not.toBeNull();
        expect(card()).toBeNull();
    });

    const foot = (): HTMLElement | null => screen.queryByTestId("time-lamp-open-menubar");

    it("Menu bar timer at the foot opens it, and the Timer's panel takes over: this one closes, focus back on the lamp", async () => {
        const {timerApi, uiPrefs, patch} = await mountWithMenuBar({prefs: {menuBarTimer: "on"}});
        await press("T");
        expect(card()).toBeNull();
        const button = foot() as HTMLElement;
        expect(button.textContent?.replace(/\s+/g, " ").trim()).toBe("Menu bar timer m");
        expect(button.closest("footer")?.contains(screen.getByTestId("time-lamp-open-track"))).toBe(true);
        await fireEvent.click(button);
        await vi.waitFor(() => expect(timerApi.open).toHaveBeenCalledTimes(1));
        await vi.waitFor(() => expect(panel()).toBeNull());
        expect(document.activeElement).toBe(lampButton());
        expect(uiPrefs.menuBarTimer).toBe("on");
        expect(patch).not.toHaveBeenCalled();
    });

    it("m opens it whenever the panel is open, the card answered or not; an off stays off", async () => {
        const {timerApi, uiPrefs, patch} = await mountWithMenuBar({prefs: {menuBarTimer: "off"}});
        await press("T");
        expect(card()).toBeNull();
        const time = keymap.help.find((section) => section.group === "Time");
        expect(time?.rows.map((r) => [r.keys, r.label])).toContainEqual(["m", "Open the menu bar timer"]);
        await press("m", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(timerApi.open).toHaveBeenCalledTimes(1));
        await vi.waitFor(() => expect(panel()).toBeNull());
        expect(uiPrefs.menuBarTimer).toBe("off");
        expect(patch).not.toHaveBeenCalled();
    });

    it.each([
        ["where the Timer isn't", {available: false}],
        ["before time tracking is set up", {state: trackState({configured: false})}],
    ] as const)("has no Menu bar timer, and m does nothing, %s", async (_case, options) => {
        const {timerApi} = await mountWithMenuBar({...options, prefs: {menuBarTimer: "on"}});
        await press("T");
        expect(foot()).toBeNull();
        await press("m", document.activeElement as HTMLElement);
        expect(timerApi.open).not.toHaveBeenCalled();
        expect(panel()).not.toBeNull();
        expect(keymap.help.find((section) => section.group === "Time")?.rows.some((r) => r.keys === "m")).toBe(false);
    });

    it("a failure says why in the panel, never in the card or elsewhere, and keeps it open; the next open starts clean", async () => {
        const {timerApi, menuBar} = await mountWithMenuBar({prefs: {menuBarTimer: "on"}});
        timerApi.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "Ledgeline Timer didn't open: damaged"));
        await press("T");
        await fireEvent.click(foot() as HTMLElement);
        const alert = await screen.findByTestId("time-lamp-menubar-error");
        expect(alert.getAttribute("role")).toBe("alert");
        expect(alert.textContent).toBe("The menu bar timer didn't open. Ledgeline Timer didn't open: damaged");
        expect(panel()?.contains(alert)).toBe(true);
        expect(screen.queryByTestId("time-menubar-error")).toBeNull();
        expect(menuBar.errorAt("track")).toBeNull();
        expect(menuBar.errorAt("settings")).toBeNull();
        await press("Escape", document.activeElement as HTMLElement);
        await settle();
        await press("T");
        expect(screen.queryByTestId("time-lamp-menubar-error")).toBeNull();
        await press("m", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(panel()).toBeNull());
        expect(timerApi.open).toHaveBeenCalledTimes(2);
    });
});
