// Track, mounted over a fake API: the ten slots (pins, recent, Other…) with
// today's totals and the running one's since-time; its bare keys — a digit
// toggles, 0 picks another account (or creates one), +/- adjust the
// selected slot, Shift+- snaps, n writes a note, . stops, e changes a pin,
// c shows today's card, j/k or ↓/↑ select; slot 0 always reads Other…, the
// account it remembers beside it and first in the search; the help
// sheet's Track group; and, where the menu bar timer can open, Menu bar
// timer and `m`, with Track's own error.
import {cleanup, fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {EditorApiError} from "#lib/editorApi.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import type {TrackState} from "#lib/time/types.js";
import {fakeApi, fakeTimerApi, running, trackState, withOther} from "./fixtures.js";
import {MenuBarTimer, type MenuBarPrefs} from "./menuBar.svelte.js";
import {Tracker} from "./tracker.svelte.js";
import TrackView from "./TrackView.svelte";

async function mount(state: TrackState = trackState(), pick: number | null = null, menuBar: MenuBarTimer | null = null) {
    let current = state;
    const api = fakeApi(() => current);
    const tracker = new Tracker(api, () => 1_000_000);
    await tracker.refresh();
    const view = render(TrackView, {tracker, pick: pick === null ? null : {key: pick}, menuBar});
    return {api, tracker, set: (next: TrackState) => (current = next), rerender: view.rerender};
}

/** The menu bar timer over a fake engine, its question answered `off`. */
async function menuBarOf(available = true) {
    const api = fakeTimerApi(available);
    const prefs: MenuBarPrefs = {uiPrefsLoaded: true, menuBarTimer: "off", timerHotkey: null};
    const menuBar = new MenuBarTimer(api, prefs, () => true);
    await menuBar.refresh();
    return {api, prefs, menuBar};
}

const trackKeys = (): string[] => keymap.help.find((section) => section.group === "Track")?.rows.map((r) => r.keys) ?? [];

describe("COMPONENT Track", () => {
    listenForKeys();

    it("shows ten slots: pins, recent, and Other…, each with today's total", async () => {
        await mount(running(trackState(), 2, 600));
        const slots = within(screen.getByTestId("time-slots")).getAllByRole("button");
        expect(slots.map((b) => b.dataset.testid)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 0].map((k) => `time-slot-${k}`));
        expect(screen.getByTestId("time-slot-2").getAttribute("aria-label")).toBe("Slot 2: Acme Corp · advisory, running, 1h 10m today");
        expect(screen.getByTestId("time-slot-2").getAttribute("aria-pressed")).toBe("true");
        expect(screen.getByTestId("time-slot-2").textContent).toContain("since 14:05");
        expect(screen.getByTestId("time-slot-4-today").textContent?.trim()).toBe("15m");
        expect(screen.getByTestId("time-slot-1").textContent).toContain("yesterday");
        expect(screen.getByTestId("time-slot-5").getAttribute("aria-label")).toBe("Slot 5: empty, choose an account to pin");
        expect(screen.getByTestId("time-slot-0").textContent).toContain("Other…");
        expect(screen.getByTestId("time-track-today").textContent).toContain("Thu 26 Nov");
        expect(screen.getByTestId("time-track-today").textContent).toContain("1h 25m");
    });

    it("toggles a slot with its digit, lit at once", async () => {
        const {api} = await mount();
        await press("3");
        expect(screen.getByTestId("time-slot-3").getAttribute("aria-pressed")).toBe("true");
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({slot: 3}));
    });

    it("0 picks another account; Create account… declares it and starts it", async () => {
        const {api} = await mount();
        await press("0");
        const picker = await screen.findByTestId("time-picker");
        const input = within(picker).getByTestId("time-picker-input");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        await fireEvent.input(input, {target: {value: "clients:initech:kickoff"}});
        await fireEvent.click(within(picker).getByTestId("time-picker-create"));
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "clients:initech:kickoff"}));
        expect(api.declare).toHaveBeenCalledWith("clients:initech:kickoff");
        expect(screen.queryByTestId("time-picker")).toBeNull();
    });

    it("chooses an existing account in the picker by keys", async () => {
        const {api} = await mount();
        await press("0");
        const input = await screen.findByTestId("time-picker-input");
        await vi.waitFor(() => expect(screen.getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        await fireEvent.input(input, {target: {value: "sales"}});
        await fireEvent.keyDown(input, {key: "Enter"});
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "internal:sales"}));
    });

    it("+ and - move the selected slot by the step; ↑/↓ select", async () => {
        const {api} = await mount();
        await press("ArrowDown");
        await press("+");
        await vi.waitFor(() => expect(api.adjust).toHaveBeenLastCalledWith({account: "clients:acme:advisory"}, 5));
        await press("ArrowDown");
        await press("-");
        await vi.waitFor(() => expect(api.adjust).toHaveBeenLastCalledWith({account: "clients:globex:audit"}, -5));
        await press("ArrowUp");
        await press("=");
        await vi.waitFor(() => expect(api.adjust).toHaveBeenLastCalledWith({account: "clients:acme:advisory"}, 5));
    });

    it("j and k select as ↓ and ↑ do, and type in a field", async () => {
        const {api} = await mount();
        await press("j");
        expect(document.activeElement).toBe(screen.getByTestId("time-slot-2"));
        await press("+", document.activeElement as HTMLElement);
        await vi.waitFor(() => expect(api.adjust).toHaveBeenLastCalledWith({account: "clients:acme:advisory"}, 5));
        await press("j", document.activeElement as HTMLElement);
        await press("j", document.activeElement as HTMLElement);
        await press("k", document.activeElement as HTMLElement);
        expect(document.activeElement).toBe(screen.getByTestId("time-slot-3"));
        expect(screen.getByTestId("time-slot-3").dataset.selected).toBe("");

        await press("n", document.activeElement as HTMLElement);
        const input = (await screen.findByTestId("time-note-input")) as HTMLInputElement;
        expect(await press("j", input)).toBe(true);
        expect(document.activeElement).toBe(input);
    });

    it("slot 0 reads Other… with the account it remembers; a click opens the search on it, and Enter toggles it", async () => {
        const {api} = await mount(withOther());
        const other = screen.getByTestId("time-slot-0");
        expect(other.textContent).toContain("Other…");
        expect(screen.getByTestId("time-slot-0-remembered").textContent).toBe("Initech · discovery");
        expect(screen.getByTestId("time-slot-0-today").textContent?.trim()).toBe("20m");
        expect(other.getAttribute("aria-label")).toBe("Slot 0: choose an account (Initech · discovery, stopped, 20m today)");

        await fireEvent.click(other);
        const picker = await screen.findByTestId("time-picker");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        const first = within(picker).getAllByRole("option")[0];
        expect(first.getAttribute("aria-selected")).toBe("true");
        expect(first.textContent).toContain("discovery");
        expect(first.textContent).toContain("current");
        expect(api.toggle).not.toHaveBeenCalled();
        await fireEvent.keyDown(within(picker).getByTestId("time-picker-input"), {key: "Enter"});
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalledWith({account: "clients:initech:discovery"}));
    });

    it("slot 0 running shows ▶ and its figure beside Other…", async () => {
        await mount(running(withOther(), 0, 600));
        const other = screen.getByTestId("time-slot-0");
        expect(other.getAttribute("aria-pressed")).toBe("true");
        expect(other.textContent).toContain("▶");
        expect(other.textContent).toContain("Other…");
        expect(screen.getByTestId("time-slot-0-today").textContent?.trim()).toBe("30m");
        expect(other.getAttribute("aria-label")).toBe("Slot 0: choose an account (Initech · discovery, running, 30m today)");
    });

    it("Shift+- snaps and . stops the running timer", async () => {
        const {api} = await mount(running(trackState(), 2, 600));
        await press("_");
        await vi.waitFor(() => expect(api.snap).toHaveBeenCalled());
        await press(".");
        await vi.waitFor(() => expect(api.stop).toHaveBeenCalledWith({}));
    });

    it("n writes today's note on the selected slot", async () => {
        const {api} = await mount();
        await press("2");
        await press("n");
        const input = (await screen.findByTestId("time-note-input")) as HTMLInputElement;
        expect(input.value).toBe("call with Fred about the K-1");
        await fireEvent.input(input, {target: {value: "call about the K-1"}});
        await fireEvent.keyDown(input, {key: "Enter"});
        await vi.waitFor(() => expect(api.note).toHaveBeenCalledWith({account: "clients:acme:advisory"}, "call about the K-1"));
        await vi.waitFor(() => expect(screen.queryByTestId("time-note")).toBeNull());
    });

    it("e changes the selected pin, saved in its place", async () => {
        const {api} = await mount();
        await press("ArrowDown");
        await press("ArrowDown");
        await press("e");
        const picker = await screen.findByTestId("time-picker");
        expect(picker.textContent).toContain("Pin to slot 3");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        await fireEvent.input(within(picker).getByTestId("time-picker-input"), {target: {value: "internal:sales"}});
        await fireEvent.keyDown(within(picker).getByTestId("time-picker-input"), {key: "Enter"});
        await vi.waitFor(() =>
            expect(api.savePrefs).toHaveBeenCalledWith({pinned: ["clients:acme:tax-return", "clients:acme:advisory", "internal:sales", "internal:admin"]})
        );
    });

    it("an empty pin's digit asks what to pin", async () => {
        await mount();
        await press("5");
        expect((await screen.findByTestId("time-picker")).textContent).toContain("Pin to slot 5");
    });

    it("c shows today's card, per account with notes, with Copy", async () => {
        await mount();
        await press("c");
        const card = await screen.findByTestId("time-card");
        await vi.waitFor(() => expect(within(card).getAllByTestId("time-card-row")).toHaveLength(2));
        expect(card.textContent).toContain("call with Fred about the K-1");
        expect(within(card).getByTestId("time-card-total").textContent).toBe("1h 15m");
        const writeText = vi.fn(async () => undefined);
        Object.defineProperty(navigator, "clipboard", {value: {writeText}, configurable: true});
        await fireEvent.click(within(card).getByTestId("time-card-copy"));
        await vi.waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining("Acme Corp · advisory")));
        await press("c");
        expect(screen.queryByTestId("time-card")).toBeNull();
    });

    it("says when today's card couldn't be read; Retry reads it", async () => {
        const {api} = await mount();
        api.dayLines.mockRejectedValueOnce(new Error("the server stopped"));
        await press("c");
        expect((await screen.findByTestId("time-card-failed")).textContent).toContain("The server stopped");
        await fireEvent.click(screen.getByRole("button", {name: "Retry"}));
        await vi.waitFor(() => expect(screen.getAllByTestId("time-card-row")).toHaveLength(2));
        expect(screen.queryByTestId("time-card-failed")).toBeNull();
    });

    it("opens the picker at once for ?pick=0", async () => {
        await mount(trackState(), 0);
        expect((await screen.findByTestId("time-picker")).textContent).toContain("Track another account");
    });

    it("opens it again for the next request, after an account was chosen", async () => {
        const {api, rerender} = await mount(trackState(), 0);
        const picker = await screen.findByTestId("time-picker");
        await vi.waitFor(() => expect(within(picker).getAllByTestId("time-picker-option").length).toBeGreaterThan(0));
        await fireEvent.click(within(picker).getAllByTestId("time-picker-option")[0]);
        await vi.waitFor(() => expect(api.toggle).toHaveBeenCalled());
        await vi.waitFor(() => expect(screen.queryByTestId("time-picker")).toBeNull());
        await rerender({pick: {key: 0}});
        expect((await screen.findByTestId("time-picker")).textContent).toContain("Track another account");
    });

    it("lists its keys under Track in the help sheet, slot keys once", async () => {
        await mount(running(trackState(), 2, 60));
        expect(trackKeys()).toEqual(["1", "j", "k", "+", "-", "_", "n", ".", "e", "c"]);
    });

    it("Menu bar timer and m open the menu bar timer, listed under Track; an off stays off", async () => {
        const {api, prefs, menuBar} = await menuBarOf();
        await mount(trackState(), null, menuBar);
        const button = within(screen.getByTestId("time-controls")).getByTestId("time-menubar-track");
        expect(button.textContent?.replace(/\s+/g, " ").trim()).toBe("Menu bar timer m");
        expect(button.classList.contains("btn-ghost")).toBe(true);
        expect(trackKeys()).toEqual(["1", "j", "k", "+", "-", "n", "e", "c", "m"]);
        await fireEvent.click(button);
        await vi.waitFor(() => expect(api.open).toHaveBeenCalledTimes(1));
        await vi.waitFor(() => expect(menuBar.busy).toBe(false));
        await press("m");
        await vi.waitFor(() => expect(api.open).toHaveBeenCalledTimes(2));
        expect(prefs.menuBarTimer).toBe("off");
        expect(screen.queryByTestId("time-track-menubar-error")).toBeNull();
    });

    it("has no Menu bar timer, and m does nothing, where the Timer isn't", async () => {
        const {api, menuBar} = await menuBarOf(false);
        await mount(trackState(), null, menuBar);
        expect(screen.queryByTestId("time-menubar-track")).toBeNull();
        await press("m");
        expect(api.open).not.toHaveBeenCalled();
        expect(trackKeys()).not.toContain("m");
    });

    it("says why the menu bar timer didn't open, on Track alone; a fresh visit starts clean", async () => {
        const {api, menuBar} = await menuBarOf();
        api.open.mockRejectedValueOnce(new EditorApiError(500, "internal", "Ledgeline Timer didn't open: damaged"));
        await mount(trackState(), null, menuBar);
        await press("m");
        const alert = await screen.findByTestId("time-track-menubar-error");
        expect(alert.getAttribute("role")).toBe("alert");
        expect(alert.textContent).toBe("The menu bar timer didn't open. Ledgeline Timer didn't open: damaged");
        expect(menuBar.errorAt("panel")).toBeNull();
        expect(menuBar.errorAt("settings")).toBeNull();
        cleanup();
        await mount(trackState(), null, menuBar);
        expect(screen.queryByTestId("time-track-menubar-error")).toBeNull();
    });
});
