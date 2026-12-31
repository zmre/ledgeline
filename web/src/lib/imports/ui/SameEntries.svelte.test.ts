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
import {qbJournalStore} from "../qbJournalStore.svelte";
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
    leftOut: true,
    ifSame: "Nothing is added, and yours gets the file's id.",
});

const page = (body: unknown): Response => new Response(JSON.stringify(body), {headers: {"Content-Type": "application/json"}});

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
const importButton = (): HTMLButtonElement => screen.getByTestId<HTMLButtonElement>("qb-commit");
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
        const asked = await mount("same-list", {"/similar": page}, {idMatches}, bookCommit({imported: 8, same: 1, leftOut: [similar("a")]}));
        const rows = within(await screen.findByTestId("same-list")).getAllByTestId("same-entry");
        expect(rows).toHaveLength(2);
        expect(rows[0].textContent).toContain("Corner Market");
        expect(rows[0].textContent).toContain("Same amount and payee, in assets:bank");
        expect(text("qb-summary")).toContain("so 7 new ones would be added");

        await fireEvent.click(screen.getByRole("checkbox", {name: "Add MARKET b of 2024-02-03 too"}));
        expect(text("qb-summary")).toContain("so 8 new ones would be added");
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).toMatchObject({same: [{id: "a", index: 4}]});
        expect(text("qb-same")).toContain("1 entry wasn't added, because you had it already. Yours now has the file's id.");
        const left = within(screen.getByTestId("same-left-out")).getAllByRole("listitem");
        expect(left).toHaveLength(1);
        expect(left[0].textContent).toContain("MARKET a");
        expect(left[0].textContent).toContain("Corner Market");
        expect(left[0].textContent).toContain("id:a");
        expect(text("qb-same")).toContain("import the file again, and tick it");
    });

    it("sends nothing to leave out when every one is ticked", async () => {
        const asked = await mount("same-all-added", {"/similar": {total: 1, entries: [similar("a")]}}, {similar: 1});
        await fireEvent.click(await screen.findByRole("checkbox", {name: "Add MARKET a of 2024-02-03 too"}));
        await fireEvent.click(importButton());
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0]).not.toHaveProperty("same");
    });

    it("adds a transfer whose other side may be there, unless its tick is cleared", async () => {
        const transfer = (id: string, index: number, replaces: boolean) => ({
            ...similar(id),
            existing: {index, date: "2024-02-03", description: "Savings", amount: "$-12.00"},
            same: ["transfer"],
            replaces,
            leftOut: false,
        });
        // One new split may be the other side of two transfers.
        const entries = [similar("a"), transfer("b", 5, false), transfer("c", 6, true), transfer("c", 7, true)];
        const none = {inFile: 0, inBooks: 0, joined: 0, matched: 0, skipped: 0, missing: 0};
        const transactions = {...none, inFile: 9, inBooks: 8, matched: 1};
        const arrival = {transactions, notes: none, checkNumbers: none, classes: none, missing: [], missingTotal: 0, missingEarlier: 0, leftOut: []};
        const idMatches = {new: 9, unchanged: 3, conflicting: [], conflictingTotal: 0};
        const result = bookCommit({imported: 7, same: 3, leftOut: [similar("a"), entries[1], entries[2]]});
        const asked = await mount("same-transfer", {"/similar": {total: 4, entries}}, {similar: 4, idMatches, arrival}, result);
        // Before the list has come, too.
        expect(qbJournalStore.sameCount).toBe(1);
        const rows = await screen.findAllByTestId("same-entry");
        expect(text("same-offer")).toContain("One new entry looks like one you have already");
        expect(text("same-transfers")).toContain("3 new entries may be the other side of a transfer you have already.");
        expect(rows[1].textContent).toContain("Perhaps the two sides of one transfer, in assets:bank");
        expect(rows.map((row) => within(row).getByRole<HTMLInputElement>("checkbox").checked)).toEqual([false, true, true, true]);
        expect(text("qb-summary")).toContain("so 8 new ones would be added");

        await fireEvent.click(within(rows[1]).getByRole("checkbox"));
        await fireEvent.click(within(rows[2]).getByRole("checkbox"));
        // The split takes the place of the entry it is joined with, so it is still added.
        expect(text("qb-summary")).toContain("so 7 new ones would be added");
        expect(qbJournalStore.matchedCount).toBe(1);
        await fireEvent.click(importButton());
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0].same).toEqual([
            {id: "a", index: 4},
            {id: "b", index: 5},
            {id: "c", index: 6},
        ]);
        expect(text("qb-joined")).toBe("2 transfers were joined with their other sides.");
        expect(text("qb-same")).toContain("1 entry wasn't added");
        expect(within(screen.getByTestId("same-left-out")).getAllByRole("listitem")).toHaveLength(1);
    });

    it("adds one that does more than the entry it looks like, unless its tick is cleared", async () => {
        const ifSame = "Yours gets a line, assets:savings $100.00.";
        const entries = [similar("a"), {...similar("b"), leftOut: false, ifSame}];
        const asked = await mount("same-part", {"/similar": {total: 2, entries}});
        const rows = await screen.findAllByTestId("same-entry");
        expect(rows.map((row) => within(row).getByRole<HTMLInputElement>("checkbox").checked)).toEqual([false, true]);
        expect(text("same-offer")).toContain("One new entry looks like one you have already");
        expect(text("same-parts")).toContain("One new entry has a line like one of yours.");
        expect(screen.queryByTestId("same-transfers")).toBeNull();
        const answers = rows.map((row) => within(row).getByTestId("same-answer").textContent?.trim());
        expect(answers).toEqual([
            "Nothing is added, and yours gets the file's id.",
            `Ticked, it is added and yours stays as it is. Cleared: ${ifSame}`,
        ]);
        await fireEvent.click(within(rows[1]).getByRole("checkbox"));
        await fireEvent.click(importButton());
        await screen.findByTestId("qb-result");
        expect(sent(asked, "/commit")[0].same).toHaveLength(2);
    });

    it("reads all of a long list before Import can be pressed", async () => {
        const held = {preview: bookPreview("same-more", {similar: 2, sources: [bookSource("Garden")]})};
        const engine = bookEngine(held, {"/version": "1.52"});
        let second: (page: Response) => void = () => {};
        const asked: string[] = [];
        vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
            if (!url.endsWith("/similar")) return engine.fetch(url, init);
            asked.push(String(init?.body));
            return asked.length === 1
                ? Promise.resolve(page({total: 2, entries: [similar("a")]}))
                : new Promise<Response>((answer) => {
                      second = answer;
                  });
        });
        render(QbJournalPanel, {props: {stageId: "same-more", format: "qif", filename: "Household.qif", accountNames: []}});
        await vi.waitFor(() => expect(asked).toHaveLength(2));
        expect(JSON.parse(asked[1])).toMatchObject({offset: 1});
        expect(importButton().disabled).toBe(true);
        expect(text("qb-import-note")).toContain("probably the same");
        second(page({total: 2, entries: [similar("b")]}));
        await vi.waitFor(() => expect(screen.getAllByTestId("same-entry")).toHaveLength(2));
        expect(importButton().disabled).toBe(false);
    });

    it("says so when it can't be read, holds Import, and tries again", async () => {
        const asked = await mount("same-failed", {"/similar": new Response("no", {status: 500})});
        const again = await screen.findByRole("button", {name: "Try again"});
        expect(importButton().disabled).toBe(true);
        await qbJournalStore.commitStage(FAKE_ENGINE, "same-failed");
        expect(sent(asked, "/commit")).toHaveLength(0);
        await fireEvent.click(again);
        await vi.waitFor(() => expect(sent(asked, "/similar")).toHaveLength(2));
    });

    it("reads the list for the preview on screen when that changed while it was read", async () => {
        const engine = bookEngine({preview: bookPreview("same-moved", {similar: 1, sources: [bookSource("Garden")]})}, {"/version": "1.52"});
        const answers: ((page: Response) => void)[] = [];
        vi.stubGlobal("fetch", (url: string, init?: RequestInit) =>
            url.endsWith("/similar") ? new Promise<Response>((answer) => answers.push(answer)) : engine.fetch(url, init)
        );
        render(QbJournalPanel, {props: {stageId: "same-moved", format: "qif", filename: "Household.qif", accountNames: []}});
        await vi.waitFor(() => expect(answers).toHaveLength(1));
        await qbJournalStore.refreshPreviewQuietly(FAKE_ENGINE, "same-moved");
        await vi.waitFor(() => expect(answers).toHaveLength(2));
        for (const answer of answers) answer(page({total: 1, entries: [similar("a")]}));
        expect(await screen.findAllByTestId("same-entry")).toHaveLength(1);
    });

    it("stops when the last answer brings an entry that wasn't shown", async () => {
        const held = {preview: bookPreview("same-unseen", {similar: 1, sources: [bookSource("Garden")]})};
        const more: Record<string, unknown> = {"/version": "1.52", "/similar": {total: 1, entries: [similar("a")]}};
        const engine = bookEngine(held, more);
        vi.stubGlobal("fetch", engine.fetch);
        render(QbJournalPanel, {props: {stageId: "same-unseen", format: "qif", filename: "Household.qif", accountNames: []}});
        await screen.findByTestId("same-list");
        held.preview = {...held.preview, similar: 2};
        more["/similar"] = {total: 2, entries: [similar("a"), similar("b")]};
        qbJournalStore.answer(FAKE_ENGINE, "same-unseen", ["Garden"], {account: "expenses:plants"});
        await fireEvent.click(importButton());
        await vi.waitFor(() => expect(screen.getAllByTestId("same-entry")).toHaveLength(2));
        await vi.waitFor(() => expect(text("qb-same-moved")).toContain("Nothing was imported."));
        expect(sent(engine.asked, "/commit")).toHaveLength(0);

        // Now they have all been shown.
        await fireEvent.click(importButton());
        await screen.findByTestId("qb-result");
        expect(sent(engine.asked, "/commit")[0].same).toHaveLength(2);
    });

    it("counts only the ticks that are still listed, and adds one changed in the review", async () => {
        const more: Record<string, unknown> = {"/version": "1.52", "/similar": {total: 2, entries: [similar("a"), similar("b")]}};
        const idMatches = {new: 9, unchanged: 3, conflicting: [], conflictingTotal: 0};
        const held = {preview: bookPreview("same-count", {similar: 2, idMatches, sources: [bookSource("Garden")]})};
        const engine = bookEngine(held, more);
        vi.stubGlobal("fetch", engine.fetch);
        render(QbJournalPanel, {props: {stageId: "same-count", format: "qif", filename: "Household.qif", accountNames: []}});
        await fireEvent.click(await screen.findByRole("checkbox", {name: "Add MARKET b of 2024-02-03 too"}));
        expect(qbJournalStore.sameCount).toBe(1);

        // Entry b isn't like one held any more, so its tick says nothing about a.
        held.preview = {...held.preview, similar: 1};
        more["/similar"] = {total: 1, entries: [similar("a")]};
        await qbJournalStore.refreshPreviewQuietly(FAKE_ENGINE, "same-count");
        await vi.waitFor(() => expect(screen.getAllByTestId("same-entry")).toHaveLength(1));
        expect(qbJournalStore.sameCount).toBe(1);

        const item = {ref: {kind: "qb", id: "a"}, fingerprint: "f-a", txn: null};
        qbJournalStore.reviewSink.stage({overrides: [{item, ops: [{op: "setDescription", description: "Other"}]}], journalEdits: []} as never);
        await tick();
        const box = screen.getByRole<HTMLInputElement>("checkbox", {name: "Add MARKET a of 2024-02-03 too"});
        expect(box.checked).toBe(true);
        expect(box.disabled).toBe(true);
        expect(qbJournalStore.sameCount).toBe(0);
        await fireEvent.click(importButton());
        await screen.findByTestId("qb-result");
        const body = sent(engine.asked, "/commit")[0];
        expect(body).toHaveProperty("overrides");
        expect(body).not.toHaveProperty("same");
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
