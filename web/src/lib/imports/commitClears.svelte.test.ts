// What a landed import forgets, in the client build: the stores compare the
// request they sent with the one the answer is for, which the server build the
// `unit` project uses cannot get wrong.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {CAPABILITIES, STAGE, upload} from "#lib/testing/importFixtures.js";
import {qbStagedTxnWire, stagedTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";
import {importStore} from "./importStore.svelte";
import {qbJournalStore} from "./qbJournalStore.svelte";

const REVIEWED = {op: "setTxnTag", name: "reviewed", value: "2026-10-30"} as const;
const URL_ = "http://engine.test";

const DRY_RUN = {
    ok: true,
    entries: "…",
    count: 1,
    status: "would import",
    skipped: null,
    balance: null,
    cliCommand: "ledgeline import",
    idMatches: null,
    txns: [stagedTxnWire(txnFixture(1, "HARDWARE STORE"), {fingerprint: "gen-1"})],
    records: {aligned: false, header: null, fields: null, rows: []},
    overrides: 0,
    cliNote: null,
    idMatchingUnavailable: null,
    reviewUnavailable: null,
    skippedByRules: null,
};

const QB_PREVIEW = {
    stageId: "s1",
    transactionCount: 1,
    postingCount: 2,
    dateFormat: {format: "%m/%d/%Y", ambiguous: false},
    unmappedAccounts: [],
    sample: [],
    idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0},
    review: {all: 1, unknown: 1},
};
const QB_ENTRIES = {total: 1, entries: [qbStagedTxnWire(txnFixture(1, "Office supplies"), "1042")]};

let table: Record<string, unknown> = {};
let asked: string[] = [];

beforeEach(async () => {
    asked = [];
    table = {
        "/version": "1.52",
        "/api/import/capabilities": CAPABILITIES,
        "/api/import/stage": STAGE,
        "/api/import/dry-run": DRY_RUN,
        "/api/import/commit": {
            csvWritten: "import/2026/bank.csv",
            journalWritten: "2026/2026.journal",
            imported: 1,
            ordering: {inOrder: true, moves: []},
            overrides: 1,
            journalEdited: 1,
        },
        "/api/import/qb-journal/s1/preview": QB_PREVIEW,
        "/api/import/qb-journal/s1/entries": QB_ENTRIES,
        "/api/import/qb-journal/commit": {
            imported: 1,
            updated: 0,
            idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0},
            ordering: {inOrder: true, files: []},
            overrides: 1,
            journalEdited: 1,
        },
    };
    vi.stubGlobal("fetch", (url: string) => {
        asked.push(url);
        const key = Object.keys(table).find((route) => url.endsWith(route));
        return Promise.resolve(key === undefined ? new Response("no route", {status: 404}) : new Response(JSON.stringify(table[key]), {status: 200}));
    });
    if (settings.serverUrl === null) await settings.setServerUrl(URL_);
});

afterEach(() => vi.unstubAllGlobals());

describe("UNIT a landed import, client build", () => {
    it("drops the review edits a CSV import carried", async () => {
        await importStore.reloadCapabilities(URL_);
        await importStore.offerFile(upload("bank.csv"));
        await importStore.runDryRun();
        const [card] = importStore.stagedTxns;
        if (card === undefined) throw new Error("no staged card");
        importStore.reviewSink.stage({overrides: [{item: card, ops: [REVIEWED]}], journalEdits: [{index: 40, fingerprint: "j40", ops: [REVIEWED]}]});

        await importStore.writeChanges();

        expect(importStore.committed?.imported).toBe(1);
        expect(importStore.overrideCount).toBe(0);
        expect(importStore.journalEditCount).toBe(0);
        // The result still answers for the form: clearing the edits must not hide it.
        expect(importStore.committedView).toBe("data");
    });

    it("drops the edits a QuickBooks import carried, and reads the moved-on preview again", async () => {
        await qbJournalStore.ensurePreview(URL_, "s1");
        const card = (await qbJournalStore.entriesFor(URL_, "all"))?.[0];
        if (card === undefined) throw new Error("no staged card");
        qbJournalStore.reviewSink.stage({overrides: [{item: card, ops: [REVIEWED]}], journalEdits: [{index: 7, fingerprint: "j7", ops: [REVIEWED]}]});
        const reads = (): number => asked.filter((url) => url.endsWith("/qb-journal/s1/preview")).length;
        expect(reads()).toBe(1);

        await qbJournalStore.commitStage(URL_, "s1");

        expect(qbJournalStore.commitError).toBeNull();
        expect(qbJournalStore.overrideCount).toBe(0);
        expect(qbJournalStore.journalEditCount).toBe(0);
        expect(reads()).toBe(2);
    });
});
