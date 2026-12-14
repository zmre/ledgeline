// A rules file edited while the candidate cards are on screen: the store asks
// the engine whether the cards' rules files still read the same, and ranks
// the cards again when they do not, updating them in place without moving
// them or the user's choice. One check covers the cards and the dry run. Its
// own file, so this module instance starts with nothing staged.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import {CAPABILITIES, STAGE, upload} from "#lib/testing/importFixtures.js";
import {stagedTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";
import {importStore} from "./importStore.svelte";

const ENGINE = "http://engine.test";
const BANK = "import/2026/bank.csv.rules";
const CARD = "import/2026/card.csv.rules";
const FRESH = "import/2026/fresh.csv.rules";

type Wire = Record<string, unknown>;

function candidate(id: string, score: number, description: string, account1 = "assets:bank:checking"): Wire {
    return {
        id,
        label: id.split("/").pop()?.replace(".csv.rules", "") ?? id,
        score,
        account1,
        signals: {txns: 1, postings: 2, amountlessPostings: 0, bareCommodityAmounts: 0, unknownAccounts: 0},
        sample: [{date: "2026-06-24", description, postings: ["assets:bank:checking  $-6.45", "expenses:food  $6.45"]}],
    };
}

function dryRunWire(rulesRevision: string | null): Wire {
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
        overrides: 0,
        cliNote: null,
        idMatchingUnavailable: null,
        reviewUnavailable: null,
        rulesRevision,
    };
}

interface Engine {
    /** What `rules-revision` answers for the cards now: the files as they are on disk. */
    cards: string | null;
    /** What it answers for the dry run's rules file now. */
    rules: string | null;
    /** What the next ranking produces, best first. */
    ranked: Wire[];
    /** Hold `rules-revision` answers until released, to test a check in flight. */
    hold: boolean;
    release: () => void;
    calls: {url: string; body: Wire | undefined}[];
}

function engine(initial: {cards: string | null; rules?: string | null; candidates?: Wire[]}): Engine {
    const staged = initial.candidates ?? [candidate(BANK, 0.98, "STARBUCKS"), candidate(CARD, 0.4, "STARBUCKS")];
    const state: Engine = {cards: initial.cards, rules: initial.rules ?? null, ranked: staged, hold: false, release: () => {}, calls: []};
    const json = (value: unknown): Response => new Response(JSON.stringify(value), {status: 200});
    vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
        const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Wire) : undefined;
        state.calls.push({url, body});
        if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
        if (url.endsWith("/api/import/capabilities")) return Promise.resolve(json(CAPABILITIES));
        if (url.endsWith("/api/import/stage")) {
            return Promise.resolve(json({...STAGE, candidates: staged, ...(state.cards === null ? {} : {candidatesRevision: state.cards})}));
        }
        if (url.endsWith("/api/import/dry-run")) return Promise.resolve(json(dryRunWire(state.rules)));
        if (url.endsWith("/api/import/rules-revision")) {
            const answer = json({rulesRevision: body?.rulesId === undefined ? null : state.rules, candidatesRevision: state.cards});
            if (!state.hold) return Promise.resolve(answer);
            return new Promise((resolve) => {
                state.release = () => resolve(answer);
            });
        }
        if (url.endsWith("/api/import/candidates")) {
            const unchanged = body?.since !== undefined && body.since === state.cards;
            return Promise.resolve(json({candidates: unchanged ? null : state.ranked, candidatesRevision: state.cards}));
        }
        if (url.endsWith("/api/import/commit")) {
            return Promise.resolve(json({csvWritten: "import/bank.csv", journalWritten: "main.journal", imported: 1, ordering: {inOrder: true, moves: []}}));
        }
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    return state;
}

const calls = (state: Engine, suffix: string): {url: string; body: Wire | undefined}[] => state.calls.filter((call) => call.url.endsWith(suffix));
const ids = (): string[] => importStore.staged?.candidates.map((card) => card.id) ?? [];
const sampleOf = (id: string): string | undefined => importStore.staged?.candidates.find((card) => card.id === id)?.sample[0]?.description;

beforeEach(async () => {
    engine({cards: null});
    if (settings.serverUrl === null) await settings.setServerUrl(ENGINE);
    await importStore.reloadCapabilities(ENGINE);
});

afterEach(() => vi.unstubAllGlobals());

async function staged(state: Engine): Promise<void> {
    await importStore.offerFile(upload("bank.csv"));
    expect(importStore.staged?.candidatesRevision).toBe(state.cards);
    state.calls = [];
}

describe("UNIT importStore — the candidate cards follow a rules edit", () => {
    it("asks about the cards alone while no dry run is on screen, and ranks nothing when they read the same", async () => {
        const state = engine({cards: "c1"});
        await staged(state);

        expect(await importStore.checkRules()).toBe(false);
        expect(calls(state, "/rules-revision").map((call) => call.body)).toEqual([{stageId: "stage-1"}]);
        expect(calls(state, "/candidates")).toEqual([]);
    });

    it("ranks the cards again when their rules moved, updates them in place, and then settles", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        expect(sampleOf(BANK)).toBe("STARBUCKS");

        state.cards = "c2";
        state.ranked = [candidate(BANK, 0.9, "STARBUCKS TREATS"), candidate(CARD, 0.4, "STARBUCKS")];
        expect(await importStore.checkRules()).toBe(true);
        expect(calls(state, "/candidates").map((call) => call.body)).toEqual([{stageId: "stage-1", since: "c1"}]);
        expect(sampleOf(BANK)).toBe("STARBUCKS TREATS");
        expect(importStore.staged?.candidates[0]?.score).toBe(0.9);
        expect(importStore.staged?.candidatesRevision).toBe("c2");

        state.calls = [];
        expect(await importStore.checkRules()).toBe(false);
        expect(calls(state, "/candidates")).toEqual([]);
    });

    it("keeps the order on screen and the user's choice, appends new files and drops vanished ones", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        importStore.selectCandidate(CARD);

        // The chosen file now scores worst, the other best, and a new file
        // ranks between them: nothing on screen moves.
        state.cards = "c2";
        state.ranked = [candidate(BANK, 0.99, "B"), candidate(FRESH, 0.7, "F"), candidate(CARD, 0.1, "C")];
        await importStore.checkRules();
        expect(ids()).toEqual([BANK, CARD, FRESH]);
        expect(importStore.selectedRulesId).toBe(CARD);
        expect(importStore.staged?.candidates[1]?.score).toBe(0.1);

        // The chosen file stops ranking (say, a syntax error mid-edit): its
        // card goes, the choice stays, and it is chosen again when it is back.
        state.cards = "c3";
        state.ranked = [candidate(FRESH, 0.7, "F"), candidate(BANK, 0.99, "B")];
        await importStore.checkRules();
        expect(ids()).toEqual([BANK, FRESH]);
        expect(importStore.selectedRulesId).toBe(CARD);

        state.cards = "c4";
        state.ranked = [candidate(BANK, 0.99, "B"), candidate(CARD, 0.5, "C2"), candidate(FRESH, 0.7, "F")];
        await importStore.checkRules();
        expect(ids()).toEqual([BANK, FRESH, CARD]);
        expect(importStore.selectedRulesId).toBe(CARD);
    });

    it("re-seeds the balance account from the chosen file's new account1, unless the user aimed it", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        expect(importStore.balanceAccount).toBe("assets:bank:checking");

        state.cards = "c2";
        state.ranked = [candidate(BANK, 0.98, "S", "assets:bank:savings"), candidate(CARD, 0.4, "S")];
        await importStore.checkRules();
        expect(importStore.balanceAccount).toBe("assets:bank:savings");

        importStore.setBalanceAccount("assets:bank:mine");
        state.cards = "c3";
        state.ranked = [candidate(BANK, 0.98, "S", "assets:bank:other"), candidate(CARD, 0.4, "S")];
        await importStore.checkRules();
        expect(importStore.balanceAccount).toBe("assets:bank:mine");
    });

    it("skips a tick while a check is still waiting on the engine", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        state.hold = true;
        state.cards = "c2";

        const first = importStore.checkRules();
        expect(await importStore.checkRules()).toBe(false);
        expect(calls(state, "/rules-revision")).toHaveLength(1);

        state.release();
        expect(await first).toBe(true);
        expect(calls(state, "/candidates")).toHaveLength(1);
    });

    it("skips the tick while the review overlay is open", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        state.cards = "c2";

        expect(await importStore.pollRules(true)).toBe(false);
        expect(state.calls).toEqual([]);
        expect(await importStore.pollRules(false)).toBe(true);
    });

    it("drops a ranking that lands after a new drop", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        state.cards = "c2";
        state.ranked = [candidate(BANK, 0.1, "STALE")];
        state.hold = true;

        const check = importStore.checkRules();
        state.hold = false;
        await importStore.offerFile(upload("other.csv"));
        state.release();
        expect(await check).toBe(false);
        expect(ids()).toEqual([BANK, CARD]);
        expect(sampleOf(BANK)).toBe("STARBUCKS");
    });

    it("asks nothing of an engine whose staging carries no revision", async () => {
        const state = engine({cards: null});
        await staged(state);

        expect(await importStore.checkRules()).toBe(false);
        await importStore.reloadRun();
        expect(state.calls).toEqual([]);
    });

    it("does not follow the cards once the import has been written", async () => {
        const state = engine({cards: "c1"});
        await staged(state);
        await importStore.runDryRun();
        await importStore.writeChanges();
        state.calls = [];

        state.cards = "c2";
        expect(await importStore.checkRules()).toBe(false);
        expect(state.calls).toEqual([]);
    });
});

describe("UNIT importStore — the cards and the dry run in one check", () => {
    it("asks once for both, refreshes the cards first, then re-runs the dry run", async () => {
        const state = engine({cards: "c1", rules: "r1"});
        await staged(state);
        await importStore.runDryRun();
        expect(importStore.dryRunOnScreen).toBe(true);
        state.calls = [];

        state.cards = "c2";
        state.rules = "r2";
        state.ranked = [candidate(BANK, 0.9, "TREATS"), candidate(CARD, 0.4, "STARBUCKS")];
        expect(await importStore.checkRules()).toBe(true);

        expect(calls(state, "/rules-revision").map((call) => call.body)).toEqual([{stageId: "stage-1", rulesId: BANK}]);
        const order = state.calls.map((call) => call.url.replace(ENGINE, ""));
        expect(order).toEqual(["/api/import/rules-revision", "/api/import/candidates", "/api/import/dry-run"]);
        expect(sampleOf(BANK)).toBe("TREATS");
        expect(importStore.dryRun?.rulesRevision).toBe("r2");
    });

    it("re-runs the dry run when only its rules moved, and ranks nothing", async () => {
        const state = engine({cards: "c1", rules: "r1"});
        await staged(state);
        await importStore.runDryRun();
        state.calls = [];

        state.rules = "r2";
        expect(await importStore.checkRules()).toBe(true);
        expect(calls(state, "/candidates")).toEqual([]);
        expect(calls(state, "/dry-run")).toHaveLength(1);
    });

    it("re-runs the dry run when a card refresh re-seeded the balance account it ran with", async () => {
        const state = engine({cards: "c1", rules: "r1"});
        await staged(state);
        importStore.setBalance("100.00");
        await importStore.runDryRun();
        state.calls = [];

        state.cards = "c2";
        state.ranked = [candidate(BANK, 0.98, "S", "assets:bank:savings"), candidate(CARD, 0.4, "S")];
        expect(await importStore.checkRules()).toBe(true);
        const run = calls(state, "/dry-run");
        expect(run).toHaveLength(1);
        expect(run[0]?.body?.balanceAccount).toBe("assets:bank:savings");
        expect(importStore.dryRunOnScreen).toBe(true);
    });
});

describe("UNIT importStore — the header's Refresh and the cards", () => {
    it("ranks the cards again without asking first, and re-runs the dry run on screen", async () => {
        const state = engine({cards: "c1", rules: "r1"});
        await staged(state);
        await importStore.runDryRun();
        state.calls = [];

        state.ranked = [candidate(BANK, 0.5, "REFRESHED"), candidate(CARD, 0.4, "STARBUCKS")];
        await importStore.reloadRun();

        expect(calls(state, "/rules-revision")).toEqual([]);
        expect(calls(state, "/candidates").map((call) => call.body)).toEqual([{stageId: "stage-1"}]);
        expect(calls(state, "/dry-run")).toHaveLength(1);
        expect(sampleOf(BANK)).toBe("REFRESHED");
    });

    it("ranks the cards with no dry run on screen, and runs none", async () => {
        const state = engine({cards: "c1"});
        await staged(state);

        await importStore.reloadRun();
        expect(calls(state, "/candidates")).toHaveLength(1);
        expect(calls(state, "/dry-run")).toEqual([]);
    });
});
