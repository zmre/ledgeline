// New entries that look like ones held already: listed before the import, left
// out of it, and added after all where the user says so.
//
// Every test uses its own stage id: the store reads a stage once.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {bookCommit, bookEngine, bookPreview, bookSource, type Asked} from "#lib/testing/bookFixture.js";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import QbJournalPanel from "./QbJournalPanel.svelte";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));

afterEach(() => vi.unstubAllGlobals());

const similar = (id: string): Record<string, unknown> => ({
    id,
    date: "2024-02-03",
    description: `MARKET ${id}`,
    amount: "$-12.00",
    account: "assets:bank",
    existing: {index: 4, date: "2024-02-02", description: "Corner Market", amount: "$-12.00"},
    same: ["amount", "payee"],
});

async function mount(stageId: string, more: Record<string, unknown>, over: Record<string, unknown> = {}, commit?: Record<string, unknown> | Response) {
    const engine = bookEngine({preview: bookPreview(stageId, {similar: 2, sources: [bookSource("Garden")], ...over}), commit}, {"/version": "1.52", ...more});
    vi.stubGlobal("fetch", engine.fetch);
    if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
    render(QbJournalPanel, {props: {stageId, format: "qif", filename: "Household.qif", accountNames: []}});
    await vi.waitFor(() => expect(screen.getByTestId("qb-journal-panel")).toBeTruthy());
    await tick();
    return engine.asked;
}

const text = (id: string): string => screen.getByTestId(id).textContent?.replace(/\s+/g, " ").trim() ?? "";
const sent = (asked: readonly Asked[], end: string): Record<string, unknown>[] => asked.filter(({path}) => path.endsWith(end)).map(({body}) => body);

describe("COMPONENT SameEntries", () => {
    it("is not there when no new entry looks like one held", async () => {
        const asked = await mount("same-none", {}, {similar: 0});
        expect(screen.queryByTestId("same")).toBeNull();
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).not.toHaveProperty("same");
        expect(screen.queryByTestId("qb-same")).toBeNull();
    });

    it("shows both, and leaves out the ones that aren't ticked", async () => {
        const page = {total: 2, entries: [similar("a"), similar("b")]};
        const idMatches = {new: 9, unchanged: 3, conflicting: [], conflictingTotal: 0};
        const asked = await mount("same-list", {"/similar": page}, {idMatches}, bookCommit({imported: 8, same: 1}));
        const rows = within(await screen.findByTestId("same-list")).getAllByTestId("same-entry");
        expect(rows).toHaveLength(2);
        expect(rows[0].textContent).toContain("Corner Market");
        expect(rows[0].textContent).toContain("Same amount and payee, in assets:bank");
        expect(text("qb-summary")).toContain("so 7 new ones would be added");

        await fireEvent.click(screen.getByRole("checkbox", {name: "Add MARKET b of 2024-02-03 too"}));
        expect(text("qb-summary")).toContain("so 8 new ones would be added");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).toMatchObject({same: {count: 2, except: ["b"]}});
        expect(text("qb-same")).toBe("1 entry wasn't added, because you had it already. Yours now has the file's id.");
    });

    it("reads a long list a page at a time", async () => {
        const asked = await mount("same-more", {"/similar": {total: 150, entries: [similar("a")]}}, {similar: 150});
        await fireEvent.click(await screen.findByTestId("same-more"));
        await vi.waitFor(() => expect(sent(asked, "/similar")).toHaveLength(2));
        expect(sent(asked, "/similar")[1]).toMatchObject({offset: 1});
    });

    it("says so when it can't be read, and tries again", async () => {
        const asked = await mount("same-failed", {"/similar": new Response("no", {status: 500})});
        await fireEvent.click(await screen.findByRole("button", {name: "Try again"}));
        await vi.waitFor(() => expect(sent(asked, "/similar")).toHaveLength(2));
    });

    it("reads the list again when the journal has changed under it", async () => {
        const stale = new Response(JSON.stringify("The journal has changed."), {status: 409, headers: {"Content-Type": "application/json"}});
        const asked = await mount("same-stale", {"/similar": {total: 2, entries: [similar("a"), similar("b")]}}, {}, stale);
        await screen.findByTestId("same-list");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(sent(asked, "/similar")).toHaveLength(2));
        expect(text("qb-commit-error")).toContain("Nothing was imported.");
    });
});
