// A rules file edited while an import's dry run is on screen: the store asks
// the engine whether the rules it read still read the same, and re-runs the
// dry run (review edits and all) when they do not. The header's Refresh
// re-runs it unconditionally. Its own file, so this module instance starts
// with no edits held and no run on screen.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {CAPABILITIES, STAGE, upload} from "#lib/testing/importFixtures.js";
import {stagedTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";
import {importStore} from "./importStore.svelte";

const ENGINE = "http://engine.test";
const SUPPLIES = {op: "setPostingAccount", posting: 0, account: "expenses:home:supplies"} as const;

function dryRunWire(rulesRevision: string | null, overrides = 0): Record<string, unknown> {
    return {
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
        overrides,
        cliNote: null,
        idMatchingUnavailable: null,
        reviewUnavailable: null,
        rulesRevision,
    };
}

interface Engine {
    /** What `rules-revision` answers now: the files as they are on disk. */
    revision: string | null;
    /** What the next dry run reports having read. Follows `revision` unless set. */
    runRevision?: string | null;
    calls: {url: string; body: Record<string, unknown> | undefined}[];
}

function engine(initial: string | null): Engine {
    const state: Engine = {revision: initial, calls: []};
    const json = (value: unknown): Response => new Response(JSON.stringify(value), {status: 200});
    vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
        const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : undefined;
        state.calls.push({url, body});
        if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
        if (url.endsWith("/api/import/capabilities")) return Promise.resolve(json(CAPABILITIES));
        if (url.endsWith("/api/import/stage")) return Promise.resolve(json(STAGE));
        if (url.endsWith("/api/import/dry-run")) {
            const overrides = Array.isArray(body?.overrides) ? body.overrides.length : 0;
            return Promise.resolve(json(dryRunWire(state.runRevision === undefined ? state.revision : state.runRevision, overrides)));
        }
        if (url.endsWith("/api/import/rules-revision")) return Promise.resolve(json({rulesRevision: state.revision}));
        if (url.endsWith("/api/import/commit")) {
            return Promise.resolve(json({csvWritten: "import/bank.csv", journalWritten: "main.journal", imported: 1, ordering: {inOrder: true, moves: []}}));
        }
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    return state;
}

const count = (state: Engine, suffix: string): number => state.calls.filter((call) => call.url.endsWith(suffix)).length;

beforeEach(async () => {
    engine(null);
    if (settings.serverUrl === null) await settings.setServerUrl(ENGINE);
    await importStore.reloadCapabilities(ENGINE);
});

afterEach(() => vi.unstubAllGlobals());

async function dryRunOnScreen(state: Engine): Promise<void> {
    await importStore.offerFile(upload("bank.csv"));
    await importStore.runDryRun();
    expect(importStore.dryRunOnScreen).toBe(true);
    state.calls = [];
}

describe("UNIT importStore — a rules file edited under the dry run", () => {
    it("asks nothing while no dry run is on screen", async () => {
        const state = engine("r1");
        await importStore.offerFile(upload("bank.csv"));
        state.calls = [];

        expect(await importStore.checkRules()).toBe(false);
        expect(state.calls).toEqual([]);
    });

    it("leaves the dry run alone while the rules read the same", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);

        expect(await importStore.checkRules()).toBe(false);
        expect(count(state, "/rules-revision")).toBe(1);
        expect(count(state, "/dry-run")).toBe(0);
    });

    it("re-runs the dry run once the rules changed, and then settles", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);

        state.revision = "r2";
        expect(await importStore.checkRules()).toBe(true);
        expect(count(state, "/dry-run")).toBe(1);
        expect(importStore.dryRun?.rulesRevision).toBe("r2");

        // The re-run read the new rules: nothing more to do.
        expect(await importStore.checkRules()).toBe(false);
        expect(count(state, "/dry-run")).toBe(1);
    });

    it("carries the review edits into the re-run", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);
        const [card] = importStore.stagedTxns;
        if (card === undefined) throw new Error("no staged card");
        expect(importStore.reviewSink.stage({overrides: [{item: card, ops: [SUPPLIES]}], journalEdits: []})).toEqual({ok: true});

        state.revision = "r2";
        await importStore.checkRules();

        const run = state.calls.find((call) => call.url.endsWith("/dry-run"));
        expect(run?.body?.overrides).toEqual([{ordinal: 0, fingerprint: "gen-1", ops: [SUPPLIES]}]);
        expect(importStore.overrideCount).toBe(1);
    });

    it("does not re-run a dry run that has been written", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);
        await importStore.writeChanges();
        state.calls = [];

        state.revision = "r2";
        expect(await importStore.checkRules()).toBe(false);
        expect(state.calls).toEqual([]);
    });

    it("asks nothing of an engine whose dry run carries no revision", async () => {
        const state = engine(null);
        await dryRunOnScreen(state);

        expect(await importStore.checkRules()).toBe(false);
        expect(state.calls).toEqual([]);
    });

    it("ignores a check that fails, and asks again next time", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);
        vi.stubGlobal("fetch", () => Promise.resolve(new Response("boom", {status: 500})));

        expect(await importStore.checkRules()).toBe(false);
        expect(importStore.dryRun?.ok).toBe(true);

        engine("r2");
        expect(await importStore.checkRules()).toBe(true);
    });
});

describe("UNIT importStore — the header's Refresh", () => {
    it("re-runs the dry run on screen without asking first", async () => {
        const state = engine("r1");
        await dryRunOnScreen(state);

        await importStore.reloadRun();

        expect(count(state, "/dry-run")).toBe(1);
        expect(count(state, "/rules-revision")).toBe(0);
    });

    it("does nothing when no dry run is on screen", async () => {
        const state = engine("r1");
        await importStore.offerFile(upload("bank.csv"));
        state.calls = [];

        await importStore.reloadRun();

        expect(state.calls).toEqual([]);
    });
});
