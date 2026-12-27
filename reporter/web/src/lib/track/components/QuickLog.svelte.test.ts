// The quick logger's full entry asks before it throws away a filled-in form.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {track} from "../store.svelte.js";
import type {EntryData, Slot} from "../types.js";
import QuickLog from "./QuickLog.svelte";

const SLOT = {
    key: 1,
    kind: "pinned",
    account: "habits:run",
    from: null,
    commodity: null,
    journal: "main.journal",
    template: null,
    trackerKind: "check",
    missing: false,
} as unknown as Slot;

vi.mock("../api.js", () => ({
    quickLog: vi.fn(() => new Promise(() => {})),
    fullEntry: vi.fn(() => new Promise(() => {})),
    savePinned: vi.fn(),
    fetchSlots: vi.fn(),
    fetchEntryData: vi.fn(),
    fetchTrackers: vi.fn(),
}));

beforeEach(() => {
    track.today = () => "2026-12-08";
    track.entryData = {accounts: [], templates: []} as unknown as EntryData;
    vi.spyOn(track, "loadSlots").mockImplementation(async () => (track.slots = [SLOT]));
    track.quickFull = true;
    track.quickOpen = true;
});
afterEach(() => {
    vi.restoreAllMocks();
    keymap.reset();
    track.entryData = null;
    track.slots = null;
    track.quickFull = false;
    track.quickOpen = false;
});

const escape = () => fireEvent.keyDown(document.body, {key: "Escape"});
const asking = () => screen.queryByTestId("quick-log-confirm-discard");
async function open(): Promise<void> {
    render(QuickLog);
    await screen.findByTestId("quick-log-slot");
}
const fill = () => fireEvent.input(screen.getByTestId("full-entry-description"), {target: {value: "Lift"}});

describe("a filled-in full entry", () => {
    it("closes at once when nothing was typed", async () => {
        await open();
        await escape();
        expect(track.quickOpen).toBe(false);
    });

    it("asks before Escape discards it, once", async () => {
        await open();
        await fill();
        await escape();
        expect(track.quickOpen).toBe(true);
        expect(asking()).not.toBeNull();
        await escape();
        expect(track.quickOpen).toBe(false);
    });

    it("asks before the one-line logger or a favourite replaces it", async () => {
        await open();
        await fill();
        await fireEvent.click(screen.getByTestId("quick-log-mode"));
        expect(asking()).not.toBeNull();
        await fireEvent.click(screen.getByText("Keep editing"));
        expect(asking()).toBeNull();
        await fireEvent.click(screen.getByTestId("quick-log-slot"));
        expect((screen.getByTestId("full-entry-description") as HTMLInputElement).value).toBe("Lift");
        await fireEvent.click(screen.getByText("Discard"));
        await tick();
        expect(screen.queryByTestId("full-entry")).toBeNull();
        expect(screen.getByTestId("quick-log-pick").textContent).toContain("run");
        expect(track.quickOpen).toBe(true);
    });
});
