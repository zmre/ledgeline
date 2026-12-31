// What Lock Books asks about while something is being imported.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {CAPABILITIES, STAGE, upload} from "#lib/testing/importFixtures.js";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import {importStore} from "./importStore.svelte";
import {qbJournalStore} from "./qbJournalStore.svelte";
import type {SimilarEntry} from "./importTypes";
import "./unsavedImport";

const ENGINE = "http://engine.test";
const EDIT = {index: 40, fingerprint: "j40", ops: [{op: "setDescription", description: "Rent"} as const]};
const ORDERED = {ordering: {inOrder: true, moves: [], files: []}};

/** One the import lists beside an entry the journal has. */
const HELD: SimilarEntry = {
    id: "441",
    date: "2026-03-02",
    description: "To savings",
    amount: "$50.00",
    account: "Checking",
    existing: {index: 4, date: "2026-03-02", description: "From checking", amount: "$50.00"},
    same: ["transfer"],
    replaces: false,
    leftOut: false,
    ifSame: "",
};

/** An engine that stages a file of `format`, and writes it. */
function engine(format: string): void {
    const answers: Record<string, unknown> = {
        "/version": "1.52",
        "/api/import/capabilities": CAPABILITIES,
        "/api/import/stage": {...STAGE, format},
        "/api/import/commit": {csvWritten: "bank.csv", journalWritten: "main.journal", imported: 1, ...ORDERED},
        "/api/import/save-csv": {csvWritten: "bank.csv", ...ORDERED},
        "/api/import/qb-journal/stage-1/preview": {
            stageId: STAGE.stageId,
            transactionCount: 1,
            postingCount: 2,
            dateFormat: {format: "%m/%d/%Y", ambiguous: false},
            unmappedAccounts: [],
            sample: [],
            idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0},
            review: {all: 1, unknown: 0},
        },
        "/api/import/qb-journal/commit": {
            imported: 1,
            updated: 0,
            idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0},
            ordering: {inOrder: true, files: []},
        },
    };
    vi.stubGlobal("fetch", (url: string) => {
        const answer = Object.entries(answers).find(([route]) => new URL(url).pathname.endsWith(route));
        return Promise.resolve(answer === undefined ? new Response("no route", {status: 404}) : new Response(JSON.stringify(answer[1])));
    });
}
const unsaved = (): string[] => unsavedNow().map((edit) => edit.what);
const ASKED = ["the import you’re reviewing"];

beforeEach(async () => {
    engine("csv");
    if (settings.serverUrl === null) await settings.setServerUrl(ENGINE);
    await importStore.reloadCapabilities(ENGINE);
});
afterEach(() => vi.unstubAllGlobals());

describe("UNIT what of an import would be lost", () => {
    it("is a statement that was only dropped, until it is written", async () => {
        expect(unsaved()).toEqual([]);
        await importStore.offerFile(upload("bank.csv"));
        expect(unsaved()).toEqual(ASKED);
        await importStore.writeChanges();
        expect(importStore.committedError).toBeNull();
        expect(unsaved()).toEqual([]);
        // Changes to entries the journal has wait for the next write.
        importStore.reviewSink.stage({overrides: [], journalEdits: [EDIT]});
        expect(importStore.overrideCount).toBe(0);
        expect(unsaved()).toEqual(ASKED);
        await importStore.offerFile(upload("other.csv"));
        expect(unsaved()).toEqual(ASKED);
    });

    it("is a whole book too", async () => {
        engine("quickbooks-journal");
        await importStore.offerFile(upload("book.csv"));
        await qbJournalStore.ensurePreview(ENGINE, STAGE.stageId);
        expect(unsaved()).toEqual(ASKED);
        await qbJournalStore.commitStage(ENGINE, STAGE.stageId);
        expect(qbJournalStore.commitError).toBeNull();
        expect(unsaved()).toEqual([]);
        qbJournalStore.reviewSink.stage({overrides: [], journalEdits: [EDIT]});
        expect(unsaved()).toEqual(ASKED);
    });

    it.each([
        ["a transfer that may be there", () => qbJournalStore.setAddedAnyway(HELD, false)],
        ["whether the statement matches", () => qbJournalStore.setMatchesStatement("Checking", true)],
        ["whose version of an entry to take", () => qbJournalStore.setUpdate("441", true)],
    ])("is a book again once this is changed after it was written: %s", async (_what, change) => {
        engine("quickbooks-journal");
        await importStore.offerFile(upload("book.csv"));
        await qbJournalStore.ensurePreview(ENGINE, STAGE.stageId);
        await qbJournalStore.commitStage(ENGINE, STAGE.stageId);
        expect(unsaved()).toEqual([]);
        change();
        expect(unsaved()).toEqual(ASKED);
    });
});
