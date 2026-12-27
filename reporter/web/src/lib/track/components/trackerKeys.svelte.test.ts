// Space and Enter on a tracker card: they act on the card, but a control
// focused inside it keeps them.
import {cleanup, render, screen} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap, registerKeys} from "#ui/keys/keymap.svelte.js";
import {scopeLayer} from "#lib/keys/actions.js";
import {handlerFor, resetActions} from "#lib/keys/registry.svelte.js";
import * as api from "../api.js";
import {track} from "../store.svelte.js";
import type {Tracker} from "../types.js";
import TrackerDetail from "./TrackerDetail.svelte";
import TrackToday from "./TrackToday.svelte";

vi.mock("../api.js", () => ({fetchDetail: vi.fn(), fetchTrackers: vi.fn(), logEntry: vi.fn(() => new Promise(() => {})), setGoal: vi.fn()}));

const RUN: Tracker = {
    journal: "main.journal",
    account: "habits:run",
    leaf: "run",
    kind: "check",
    unit: null,
    source: "declared",
    sourceNote: null,
    better: null,
    scale: null,
    from: null,
    missingCommodity: null,
    chips: [],
    goals: [],
    goalWarning: null,
    target: null,
    card: null,
    entries: 3,
};

function press(key: string): void {
    const event = new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true});
    document.activeElement?.dispatchEvent(event);
    keymap.handle(event);
    flushSync();
}

let stop: () => void;
beforeEach(() => {
    vi.mocked(api.logEntry).mockClear();
    track.today = () => "2026-12-08";
    track.list = {journals: ["main.journal"], today: "2026-12-08", autoSort: false, trackers: [RUN], warnings: []};
    track.busy = {};
    stop = $effect.root(() => registerKeys(scopeLayer("track", handlerFor)));
});
afterEach(() => {
    cleanup();
    stop();
    resetActions();
    keymap.reset();
    track.list = null;
});

describe("the Metrics cards", () => {
    const mount = (): {openDetail: ReturnType<typeof vi.fn>; card: HTMLElement} => {
        const openDetail = vi.fn();
        render(TrackToday, {openDetail});
        const card = screen.getByTestId("tracker-card");
        card.focus();
        flushSync();
        // The keymap has worked out what is active with the card focused.
        expect(keymap.active.length).toBeGreaterThan(0);
        return {openDetail, card};
    };

    it("Space on the card checks it off, and Enter opens its detail", () => {
        const {openDetail} = mount();
        press(" ");
        expect(api.logEntry).toHaveBeenCalledOnce();
        press("Enter");
        expect(openDetail).toHaveBeenCalledOnce();
    });

    it("Space on a button in it presses the button, and logs nothing", () => {
        const {openDetail} = mount();
        screen.getByText("Detail").focus();
        press(" ");
        expect(api.logEntry).not.toHaveBeenCalled();
        expect(openDetail).toHaveBeenCalledOnce();
    });

    it("Enter on Check off presses it rather than opening the detail", () => {
        const {openDetail} = mount();
        screen.getByTestId("check-off").focus();
        press("Enter");
        expect(openDetail).not.toHaveBeenCalled();
        expect(api.logEntry).toHaveBeenCalledOnce();
    });

    it("`o` opens the detail wherever the focus is in the card", () => {
        const {openDetail} = mount();
        screen.getByTestId("check-off").focus();
        press("o");
        expect(openDetail).toHaveBeenCalledOnce();
        expect(api.logEntry).not.toHaveBeenCalled();
    });
});

describe("a failed refresh", () => {
    it("leaves the cards on screen and offers to try again", async () => {
        render(TrackToday, {openDetail: vi.fn()});
        vi.mocked(api.fetchTrackers).mockRejectedValueOnce(new Error("hledger is busy"));
        await track.load();
        flushSync();
        expect(screen.getByTestId("tracker-card")).toBeTruthy();
        expect(screen.getByTestId("refresh-failed").textContent).toContain("hledger is busy");
        vi.mocked(api.fetchTrackers).mockResolvedValueOnce(track.list as NonNullable<typeof track.list>);
        screen.getByText("Retry").click();
        await vi.waitFor(() => expect(screen.queryByTestId("refresh-failed")).toBeNull());
    });
});

describe("a tracker's detail", () => {
    it("Space on a focused button presses it, and logs nothing", async () => {
        vi.mocked(api.fetchDetail).mockResolvedValue({name: "run", tracker: RUN, blocks: [], entries: [], notice: null} as never);
        const onInterval = vi.fn();
        render(TrackerDetail, {journal: "main.journal", account: "habits:run", interval: "D", onInterval, onBack: vi.fn()});
        await screen.findByTestId("check-off");
        expect(keymap.active.length).toBeGreaterThan(0);
        (await screen.findByText("Week")).focus();
        press(" ");
        expect(api.logEntry).not.toHaveBeenCalled();
        expect(onInterval).toHaveBeenCalledWith("W");
        (document.activeElement as HTMLElement).blur();
        press(" ");
        expect(api.logEntry).toHaveBeenCalledOnce();
    });
});
