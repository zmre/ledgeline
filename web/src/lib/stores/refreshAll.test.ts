// What the header's Refresh button re-reads.
//
// The bug it exists for was invisible to every other kind of test. Each store's
// `reload…` worked. Each store's `ensure…` correctly returned early on an
// unchanged (nonce, url) key. The button called neither of them for four of the
// five resources on screen — it called `journal.refresh` and stopped — and no
// assertion anywhere was about which of them a press reaches.
//
// So the test that matters here is not "does `reloadIndex` fetch". It is: with
// every `ensure…` key already satisfied, exactly as it is after an ordinary
// startup, does a press still put every route on the wire? That question is only
// answerable by counting requests, so this drives the REAL stores through a
// recording `fetch` stub — the seam `importStore.svelte.ts` documents.

import {describe, expect, it, vi, beforeEach, afterEach} from "vitest";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import {readFileSync} from "node:fs";
import {accountListing, accountsStore} from "#lib/accounts/accountsStore.svelte.js";
import {autoRules, ensureAutoRules} from "#lib/autoRules/store.svelte.js";
import {aliasListing, aliasStore} from "#lib/imports/aliasStore.svelte.js";
import {importStore} from "#lib/imports/importStore.svelte.js";
import {openRules, rulesIndex, rulesStore} from "#lib/imports/rulesStore.svelte.js";
import {CAPABILITIES} from "#lib/testing/importFixtures.js";
import {AUTO_RULES_LISTING} from "#lib/testing/autoRow.js";
import {FAKE_ENGINE, journalInfoBody} from "#lib/testing/fakeEngine.js";
import {holdingsData, holdingsScope} from "./holdings.svelte";
import {journal} from "./journal.svelte";
import {pricesStore} from "./prices.svelte";
import {settings} from "./settings.svelte";
import {currentRefreshState, holdUnsavedEdits, REFRESH_TARGETS, refreshEverything, refreshPlan} from "./refreshAll";

/** The same goldens `nativeDecode.test.ts` reads, so a renamed Rust field fails here too. */
const golden = (name: string): unknown => JSON.parse(readFileSync(new URL(`../../../../fixtures/rules/golden/${name}.json`, import.meta.url), "utf8"));

/** The native-wire goldens, read for the same reason and from the same place. */
const nativeGolden = (name: string): unknown => JSON.parse(readFileSync(new URL(`../../../../fixtures/native/v1/${name}.json`, import.meta.url), "utf8"));

const RULES_INDEX = golden("rules-index");
const RULES_DOC = golden("rules-doc");
const HOLDINGS_REPORT = nativeGolden("holdings");
const HOLDINGS_SERIES = nativeGolden("holdings-series");

/**
 * `/api/prices/status` has no golden: its answer depends on the server's own
 * clock ("which symbols are held TODAY"), and `fixtures/native/v1/requests.tsv`
 * admits only URIs whose bytes are the same tomorrow. Hand-written here, and
 * pinned against the real engine by `prices_endpoints.rs` instead.
 */
const PRICES_STATUS = {
    editable: true,
    quoteCommodity: "$",
    symbols: [{symbol: "AAPL", yahooTicker: "AAPL"}],
    routes: [{symbol: "AAPL", journalId: "prices.journal", create: false}],
    files: [{journalId: "prices.journal", label: "prices.journal", writable: true, priceCount: 3}],
};
/** The id the index golden carries, which is the document the editor would have open. */
const OPEN_ID = "import/2026/bank.csv.rules";

const ALIAS_LISTING = {
    editable: true,
    files: [
        {
            journalId: "2026/2026.journal",
            label: "2026.journal",
            revision: "rev-1",
            writable: true,
            aliases: [
                {
                    journalId: "2026/2026.journal",
                    index: 0,
                    line: 3,
                    pattern: "CHASE CHECKING",
                    replacement: "assets:bank:checking",
                    regex: false,
                    forwarded: true,
                    editable: true,
                },
            ],
        },
    ],
};

const ACCOUNT_LISTING = {
    editable: true,
    canCreateFile: false,
    createFileName: "accounts.journal",
    files: [
        {
            journalId: "2026/2026.journal",
            label: "2026.journal",
            revision: "rev-1",
            writable: true,
            accounts: [{journalId: "2026/2026.journal", index: 0, line: 1, name: "assets:bank:checking", tags: [{name: "type", value: "A"}], note: ""}],
        },
    ],
};

/** Every URL this test's `fetch` has been asked for, in order. */
let seen: string[] = [];
/** Set by the test that takes one resource away mid-session. */
let aliasesUnreachable = false;

const NO_DEPTH = {all: null, perRegex: []};
const HLEDGER_CONF = {
    handle: null,
    origin: null,
    createHandle: "hledger.conf",
    editable: true,
    readOnlyReason: null,
    hijacked: null,
    revision: "",
    auto: false,
    depth: {general: NO_DEPTH, balancesheet: NO_DEPTH, incomestatement: NO_DEPTH, cashflow: NO_DEPTH, balance: NO_DEPTH},
    effectiveDepth: {balancesheet: NO_DEPTH, incomestatement: NO_DEPTH, cashflow: NO_DEPTH, balance: NO_DEPTH},
    warnings: [],
};

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

function respond(url: string): Response {
    if (url.endsWith("/version")) return json("1.52");
    if (url.endsWith("/api/import/capabilities")) return json(CAPABILITIES);
    // Ahead of the bare `/prices` case below, which is the hledger-compat wire
    // route the journal feed reads and would otherwise swallow this one.
    if (url.includes("/api/prices/status")) return json(PRICES_STATUS);
    // The holdings report and trend: counted, not decoded. A 404 would be
    // counted just the same (`resource.load` records the failure and never
    // rejects), so answering properly is what keeps the assertion about the
    // button rather than about the stub.
    if (url.includes("/api/holdings")) return json(url.includes("/series") ? HOLDINGS_SERIES : HOLDINGS_REPORT);
    if (url.endsWith("/api/aliases")) return aliasesUnreachable ? new Response("boom", {status: 500}) : json(ALIAS_LISTING);
    // Ahead of the bare `/accounts` case below (the hledger-compat account-tree
    // route), which would otherwise swallow this one too.
    if (url.split("?")[0]?.endsWith("/api/accounts")) return json(ACCOUNT_LISTING);
    if (url.endsWith("/api/hledger-conf")) return json(HLEDGER_CONF);
    if (url.endsWith("/api/auto-rules")) return json(AUTO_RULES_LISTING);
    if (url.endsWith("/api/rules")) return json(RULES_INDEX);
    // The preview is decoration and `loadPreview` swallows its failure, so it is
    // deliberately left to 404 — a document that loaded must not be lost with it.
    if (url.includes("/api/rules/")) return json(RULES_DOC);
    // The journal round: one metadata request.
    if (url.endsWith("/api/journal")) return json(journalInfoBody());
    if (url.includes("/accounts")) return json([]);
    return new Response(`no route for ${url}`, {status: 404});
}

/** Requests to `path` since the counter was last reset. */
const hits = (path: string): number => seen.filter((url) => url.includes(path)).length;

beforeEach(async () => {
    seen = [];
    aliasesUnreachable = false;
    vi.stubGlobal("fetch", (input: unknown) => {
        const url = String(input);
        seen.push(url);
        return Promise.resolve(respond(url));
    });
    if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
});

afterEach(() => {
    vi.unstubAllGlobals();
    for (const name of REFRESH_TARGETS) holdUnsavedEdits(name, false);
});

describe("UNIT refreshAll — what the button reaches for", () => {
    it("is wired to the header's Refresh button", () => {
        // The defect was never inside a store. Every `reload…` below worked; the
        // BUTTON called `journal.refresh` and nothing else, so a module that
        // refreshes everything correctly and is not wired up fixes nothing.
        //
        // Mounting `+layout.svelte` would be the better test and is not
        // available: it reads `$app/state`'s page, which is populated by a real
        // navigation. So this reads the one line, on the same trade
        // `routes/effectLatch.test.ts` makes.
        const layout = readFileSync(new URL("../../routes/+layout.svelte", import.meta.url), "utf8");
        const button = /aria-label="Refresh[\s\S]*?<\/button>/.exec(layout)?.[0] ?? "";

        expect(button).toContain("refreshEverything()");
        expect(button).not.toContain("journal.refresh");
    });
});

describe("UNIT refreshAll — the plan", () => {
    it("re-reads every target by default", () => {
        expect(refreshPlan({openRulesId: "a.rules", unsaved: []})).toEqual([...REFRESH_TARGETS]);
    });

    it("names the journal, the rules index, the open document, the aliases, the accounts, the hledger config, the capabilities, the import's dry run, the automatic posting rules, the prices and the holdings", () => {
        // The list IS the definition of "everything". Pinning it is what makes
        // dropping one a failing test rather than a quiet regression — the exact
        // shape of the bug this module was written for.
        expect([...REFRESH_TARGETS].sort()).toEqual([
            "accounts",
            "aliases",
            "autoRules",
            "hledgerConf",
            "holdings",
            "importCapabilities",
            "importRun",
            "journal",
            "openRules",
            "prices",
            "rulesIndex",
        ]);
    });

    it("skips the open document when the editor has none open", () => {
        expect(refreshPlan({openRulesId: null, unsaved: []})).not.toContain("openRules");
        // Everything else still runs: no document open is not a reason to leave
        // the listing it came from stale.
        expect(refreshPlan({openRulesId: null, unsaved: []})).toContain("rulesIndex");
    });

    it("skips a resource an unsaved form is an edit of", () => {
        const plan = refreshPlan({openRulesId: "a.rules", unsaved: ["openRules", "aliases"]});

        expect(plan).not.toContain("openRules");
        expect(plan).not.toContain("aliases");
        // The refusal is per resource, not per press: the index and the journal
        // hold no user input, so an unsaved rules edit must not freeze them too.
        expect(plan).toContain("rulesIndex");
        expect(plan).toContain("journal");
    });
});

describe("UNIT refreshAll — a press, against an app that has already loaded", () => {
    /** Startup: the layout prefetches, the tabs probe, the panels open. Every dedupe key is now set. */
    async function startUp(): Promise<void> {
        await rulesStore.ensureIndex(FAKE_ENGINE, settings.serverNonce);
        await importStore.ensureCapabilities(FAKE_ENGINE, settings.serverNonce);
        await aliasStore.ensureListing(FAKE_ENGINE, settings.serverNonce);
        await accountsStore.ensureListing(FAKE_ENGINE, settings.serverNonce);
        await rulesStore.open(FAKE_ENGINE, OPEN_ID);
        // …and the Holdings tab was visited, which is what sets the price
        // status's own (nonce, url) key and loads the report behind the table.
        await pricesStore.ensureStatus(FAKE_ENGINE, settings.serverNonce);
        await holdingsData.load(FAKE_ENGINE, holdingsScope.value);
        // …and Settings › Automatic postings, keyed on the journal's generation.
        await journal.refresh({force: true});
        ensureAutoRules(FAKE_ENGINE, journal.generation);
        await vi.waitFor(() => expect(autoRules.status).toBe("ready"));
        seen = [];
    }

    it("proves the dedupe keys really are satisfied, so the test below means something", async () => {
        await startUp();

        await rulesStore.ensureIndex(FAKE_ENGINE, settings.serverNonce);
        await importStore.ensureCapabilities(FAKE_ENGINE, settings.serverNonce);
        await aliasStore.ensureListing(FAKE_ENGINE, settings.serverNonce);
        await accountsStore.ensureListing(FAKE_ENGINE, settings.serverNonce);
        await pricesStore.ensureStatus(FAKE_ENGINE, settings.serverNonce);
        ensureAutoRules(FAKE_ENGINE, journal.generation);

        expect(seen).toEqual([]);
    });

    it("re-reads the rules index, the open rules file, the aliases, the accounts and the capabilities anyway", async () => {
        // The whole bug: "pressing the reload button does reload the aliases,
        // but doesn't seem to reload the rules file". Nothing was reloaded — the
        // aliases had merely been fetched for the first time later in the
        // session, after whatever the user changed on disk.
        await startUp();

        await refreshEverything();

        expect(hits("/api/rules")).toBeGreaterThanOrEqual(2); // the index AND the open document
        expect(hits(`/api/rules/${OPEN_ID.split("/").map(encodeURIComponent).join("/")}`)).toBe(1);
        expect(hits("/api/aliases")).toBe(1);
        expect(hits("/api/accounts")).toBe(1);
        expect(hits("/api/hledger-conf")).toBe(1);
        expect(hits("/api/auto-rules")).toBe(1);
        expect(hits("/api/import/capabilities")).toBe(1);
        expect(hits("/api/journal")).toBe(1);
    });

    it("re-reads the price status and the holdings report, which nothing else re-reads", async () => {
        // Every other resource on this list is re-read by SOMETHING when the
        // server changes. These two are keyed on `(nonce, url[, scope])` and a
        // press moves none of them, so a refresh that skipped them would leave
        // the Stocks table showing the market values from before whatever the
        // user pressed Refresh to pick up.
        await startUp();

        await refreshEverything();

        expect(hits("/api/prices/status")).toBe(1);
        expect(hits("/api/holdings?")).toBe(1);
        expect(hits("/api/holdings/series")).toBe(1);
        // The Other tab was never opened, so it holds nothing to go stale.
        expect(hits("/api/holdings/other")).toBe(0);
    });

    it("leaves each store holding what it just read", async () => {
        // "A request went out" is not the claim the user is making; "the screen
        // shows what is on disk" is. These are the values the panels render.
        await startUp();

        await refreshEverything();

        expect(rulesIndex.value?.files[0]?.id).toBe(OPEN_ID);
        expect(openRules.value?.doc.id).toBe(OPEN_ID);
        expect(aliasListing.value?.files[0]?.aliases[0]?.pattern).toBe("CHASE CHECKING");
        expect(accountListing.value?.files[0]?.accounts[0]?.name).toBe("assets:bank:checking");
        expect(importStore.capabilities?.hledger.available).toBe(true);
        expect(pricesStore.status.value?.routes[0]?.journalId).toBe("prices.journal");
    });

    it("does not re-read a document the editor has unsaved edits in", async () => {
        // Re-reading it would replace the user's typing with the file's bytes
        // and say nothing. The 409-on-save path already answers this out loud.
        await startUp();
        holdUnsavedEdits("openRules", true);

        await refreshEverything();

        expect(hits("/api/rules/")).toBe(0);
        // …and the rest of the screen is refreshed regardless.
        expect(hits("/api/aliases")).toBe(1);
    });

    it("has Lock Books ask about the same edits", () => {
        holdUnsavedEdits("openRules", true);
        expect(unsavedNow().map((edit) => edit.what)).toEqual(["the rules file"]);
        holdUnsavedEdits("openRules", false);
        expect(unsavedNow()).toEqual([]);
    });

    it("reads the open document's id from the resource that holds it", async () => {
        await startUp();

        expect(currentRefreshState().openRulesId).toBe(OPEN_ID);
    });

    it("re-reads the rest when one resource has become unreachable", async () => {
        // Concurrent and `allSettled` for this: an engine that has lost one
        // route — an older build, a restart mid-press — must not turn the
        // refresh into a no-op for the other four. Each resource owns its own
        // error state and its own surface shows it.
        await startUp();
        aliasesUnreachable = true;

        await refreshEverything();

        expect(hits("/api/aliases")).toBe(1);
        expect(hits("/api/import/capabilities")).toBe(1);
        expect(hits("/api/journal")).toBe(1);
        expect(rulesIndex.value?.files[0]?.id).toBe(OPEN_ID);
    });
});
