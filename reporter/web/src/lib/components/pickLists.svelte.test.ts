// Pick lists taller than their box: the row the arrow keys choose scrolls into view.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick, type Component} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {app} from "#lib/app.svelte.js";
import AddBlockDialog from "./editor/AddBlockDialog.svelte";
import JournalChecklist from "./editor/JournalChecklist.svelte";
import NewReportDialog from "./editor/NewReportDialog.svelte";
import Chooser from "./Chooser.svelte";
import Palette from "./Palette.svelte";

const NAMES = ["a", "b", "c"];
vi.mock("#lib/api.js", async (importOriginal) => ({
    ...(await importOriginal<typeof import("#lib/api.js")>()),
    mbrSearch: vi.fn(() => Promise.resolve([])),
}));
vi.mock("#lib/editor/api.js", () => ({
    fetchTrackerBlocks: vi.fn(() => Promise.resolve(["a", "b", "c"].map((account) => ({account, kind: "count", body: ""})))),
    fetchReadyBlocks: vi.fn(() => Promise.resolve({blocks: [], tags: []})),
    fetchNewOptions: vi.fn(() => Promise.resolve({presets: ["a", "b", "c"].map((id) => ({id, label: id})), gallery: [], starters: []})),
    fetchJournals: vi.fn(() => Promise.resolve({journals: [], main: []})),
    fetchFolders: vi.fn(() => Promise.resolve([""])),
}));

const scrolled: string[] = [];
beforeEach(() => {
    scrolled.length = 0;
    vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(function (this: Element) {
        scrolled.push(this.textContent.trim());
    });
    app.recents = NAMES.map((n) => `${n}.md`);
    app.folder = {
        open: true,
        root: "/books",
        problems: [],
        reports: NAMES.map((n) => ({path: `${n}.md`, title: `Report ${n}`, url: `/${n}/`, folder: ""})),
    } as unknown as typeof app.folder;
});
afterEach(() => {
    vi.restoreAllMocks();
    app.folder = null;
    app.recents = [];
});

const lists: [string, Component<Record<string, unknown>>, Record<string, unknown>][] = [
    ["report chooser", Chooser, {}],
    ["palette", Palette, {}],
    ["new report dialog", NewReportDialog, {}],
    ["new block dialog", AddBlockDialog, {}],
    ["journal checklist", JournalChecklist, {journals: ["a.journal", "b.journal", "c.journal"]}],
] as never;

describe("the chosen row scrolls into view", () => {
    it.each(lists)("in the %s", async (name, component, props) => {
        render(component, props);
        // The palette lists reports only for what is typed.
        if (name === "palette") await fireEvent.input(screen.getByRole("textbox"), {target: {value: "Report"}});
        const rows = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>("[role='option']")];
        await vi.waitFor(() => expect(rows().length).toBeGreaterThan(1));
        await tick();
        scrolled.length = 0;
        const target = name === "journal checklist" ? screen.getByRole("listbox") : document.querySelector("input")!;
        await fireEvent.keyDown(target, {key: "ArrowDown"});
        await tick();
        expect(scrolled).toEqual([rows()[1].textContent.trim()]);
    });
});
