// The QuickBooks Journal import store, driven end to end against a stubbed
// fetch — the same seam `importStore.test.ts` uses, and for the same reason:
// what can go wrong here is the WIRING (which stage a preview answers for,
// whether a mapping save reuses the alias wire correctly, whether a commit's
// per-file ordering reaches the screen), not the decisions, which live in
// `qbJournalModel.ts` and are tested there.
//
// EVERY test gets a fresh module graph (`vi.resetModules()` + a dynamic
// re-import). `qbJournalStore`, the `preview`/`commit` resources it wraps,
// and the `aliasStore` singleton it reuses for mapping saves are all
// module-scope state shared across a whole test FILE — and this file's own
// "fetch once per stage" test would otherwise be reading state a PRIOR
// test's stage already primed, exactly the kind of cross-test bleed
// `importStore.test.ts`'s own "fresh store" test guards against.

import {bookSource, bookUnmapped} from "#lib/testing/bookFixture.js";
import {afterEach, describe, expect, it, vi} from "vitest";
import {qbStagedTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

type FetchCall = [string, RequestInit | undefined];

function routes(table: Record<string, unknown>): ReturnType<typeof vi.fn> {
    return vi.fn((url: string, init?: RequestInit) => {
        const key = Object.keys(table).find((route) => url.endsWith(route));
        const held = key === undefined ? undefined : table[key];
        const body = typeof held === "function" ? (held as (asked: unknown) => unknown)(JSON.parse(init?.body as string)) : held;
        if (body === undefined) return Promise.resolve(new Response("no route", {status: 404}));
        return Promise.resolve(body instanceof Response ? body : json(body));
    });
}

function calls(mock: ReturnType<typeof vi.fn>): FetchCall[] {
    return mock.mock.calls as FetchCall[];
}

function bodyOf(mock: ReturnType<typeof vi.fn>, suffix: string): unknown {
    const call = calls(mock).find(([url]) => url.endsWith(suffix));
    if (call === undefined) throw new Error(`no request to ${suffix}`);
    return JSON.parse(call[1]?.body as string);
}

/** A fresh, isolated `qbJournalStore` connected to a fake engine serving `table`. */
async function freshStore(table: Record<string, unknown>): Promise<{
    store: (typeof import("./qbJournalStore.svelte"))["qbJournalStore"];
    fetchMock: ReturnType<typeof vi.fn>;
}> {
    vi.resetModules();
    const fetchMock = routes({"/version": "1.52", ...table});
    vi.stubGlobal("fetch", fetchMock);
    const {settings} = await import("#lib/stores/settings.svelte.js");
    await settings.setServerUrl("http://engine.test");
    const {qbJournalStore} = await import("./qbJournalStore.svelte");
    return {store: qbJournalStore, fetchMock};
}

afterEach(() => vi.unstubAllGlobals());

const PREVIEW_UNMAPPED = {
    stageId: "s1",
    transactionCount: 2,
    postingCount: 4,
    dateFormat: {format: "%m/%d/%Y", ambiguous: false},
    unmappedAccounts: ["Riverbank BUSINESS CHECKING (0002)", "3000 Member Equity"],
    sample: [
        {id: "441", date: "2026-01-05", description: "Deposit", postings: ["Riverbank BUSINESS CHECKING (0002)  1000.00", "3000 Member Equity  -1000.00"]},
    ],
    idMatches: null,
};

const PREVIEW_MAPPED = {
    ...PREVIEW_UNMAPPED,
    unmappedAccounts: [],
    idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
};

/** Two rows the journal holds differently: `441` can be replaced, `33` only differs in its status. */
const PREVIEW_CONFLICTS = {
    ...PREVIEW_MAPPED,
    idMatches: {
        new: 0,
        unchanged: 0,
        conflicting: [
            {
                id: "441",
                index: 2,
                date: "2025-11-17",
                description: "Ridgeline Partners, LP",
                updatable: true,
                diffs: [{field: "posting 1 amount", existing: "$70000.00", incoming: "$74999.71"}],
            },
            {id: "33", index: 3, date: "2026-01-06", description: "Card charge", updatable: false, diffs: [{field: "status", existing: "*", incoming: ""}]},
        ],
        conflictingTotal: 2,
    },
};

const COMMIT = {
    imported: 2,
    updated: 0,
    idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
    ordering: {
        inOrder: false,
        files: [{journalId: "main.journal", inOrder: false, moves: [{date: "2026-01-05", description: "Deposit", fromLine: 10, toLine: 4}]}],
    },
};

describe("UNIT qbJournalStore — preview", () => {
    it("loads the preview for a stage and reports which accounts are unmapped", async () => {
        const {store} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_UNMAPPED});
        await store.ensurePreview("http://engine.test", "s1");

        expect(store.previewView).toBe("data");
        expect(store.preview?.unmappedAccounts).toEqual(["Riverbank BUSINESS CHECKING (0002)", "3000 Member Equity"]);
        expect(store.preview?.transactionCount).toBe(2);
    });

    it("fetches once per stage — a repeated call for the same stage is a no-op", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_UNMAPPED});
        await store.ensurePreview("http://engine.test", "s1");
        await store.ensurePreview("http://engine.test", "s1");

        expect(calls(fetchMock).filter(([url]) => url.endsWith("/qb-journal/s1/preview")).length).toBe(1);
    });

    it("refreshPreview always refetches, unlike ensurePreview", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_UNMAPPED});
        await store.ensurePreview("http://engine.test", "s1");
        await store.refreshPreview("http://engine.test", "s1");

        expect(calls(fetchMock).filter(([url]) => url.endsWith("/qb-journal/s1/preview")).length).toBe(2);
    });

    it("reports a stage the server does not recognise as an error surface", async () => {
        const {store} = await freshStore({"/api/import/qb-journal/gone/preview": new Response("not staged", {status: 404})});
        await store.ensurePreview("http://engine.test", "gone");

        expect(store.previewView).toBe("error");
        expect(store.previewError).not.toBeNull();
    });
});

describe("UNIT qbJournalStore — commit", () => {
    it("is not requested before the button is pressed", async () => {
        const {store} = await freshStore({});
        expect(store.commitRequested).toBe(false);
        expect(store.commitResult).toBeNull();
    });

    it("loads what was written, including per-file ordering", async () => {
        const {store} = await freshStore({"/api/import/qb-journal/commit": COMMIT});
        await store.commitStage("http://engine.test", "s1");

        expect(store.commitRequested).toBe(true);
        expect(store.commitView).toBe("data");
        expect(store.commitResult?.imported).toBe(2);
        expect(store.commitResult?.ordering.files[0]?.inOrder).toBe(false);
    });

    it("sends only the stage id when every row keeps the journal's version — no journalId, per the pipeline's own contract", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/commit": COMMIT});
        await store.commitStage("http://engine.test", "s1");

        expect(bodyOf(fetchMock, "/api/import/qb-journal/commit")).toEqual({stageId: "s1"});
    });

    it("keeps every row by default and sends the rows chosen to take the export's version", async () => {
        const {store, fetchMock} = await freshStore({
            "/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS,
            "/api/import/qb-journal/commit": {...COMMIT, updated: 1, updatedIds: ["441"]},
        });
        await store.ensurePreview("http://engine.test", "s1");
        expect(store.isUpdating("441")).toBe(false);
        store.setUpdate("441", true);
        expect(store.updateCount).toBe(1);
        await store.commitStage("http://engine.test", "s1");

        expect(bodyOf(fetchMock, "/api/import/qb-journal/commit")).toEqual({stageId: "s1", mode: "rename", updateIds: ["441"]});
        expect(store.commitResult?.updatedIds).toEqual(["441"]);
        // Applied, so the choice is spent.
        expect(store.updateCount).toBe(0);
    });

    it("chooses every replaceable row at once, and none", async () => {
        const {store} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS});
        await store.ensurePreview("http://engine.test", "s1");
        store.setUpdateAll(true);
        expect(store.isUpdating("441")).toBe(true);
        // Not replaceable: never chosen, even by "all".
        expect(store.isUpdating("33")).toBe(false);
        store.setUpdateAll(false);
        expect(store.updateCount).toBe(0);
    });

    it("drops a choice for a row that no longer conflicts once the preview is read again", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS});
        await store.ensurePreview("http://engine.test", "s1");
        store.setUpdate("441", true);
        fetchMock.mockImplementation((url: string) =>
            Promise.resolve(
                url.endsWith("/version") ? json("1.52") : url.endsWith("/qb-journal/s1/preview") ? json(PREVIEW_MAPPED) : new Response("", {status: 404})
            )
        );
        await store.refreshPreview("http://engine.test", "s1");
        expect(store.isUpdating("441")).toBe(false);
    });

    it("re-reads the preview when a choice went stale under the commit", async () => {
        const {store, fetchMock} = await freshStore({
            "/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS,
            "/api/import/qb-journal/commit": new Response("QuickBooks transaction 441 no longer differs from the journal", {status: 409}),
        });
        await store.ensurePreview("http://engine.test", "s1");
        store.setUpdate("441", true);
        await store.commitStage("http://engine.test", "s1");
        expect(store.commitView).toBe("error");
        expect(calls(fetchMock).filter(([url]) => url.endsWith("/qb-journal/s1/preview")).length).toBe(2);
    });

    it("surfaces the 400 refusal naming unmapped accounts as an error, not a thrown crash", async () => {
        const {store} = await freshStore({
            "/api/import/qb-journal/commit": new Response("these QuickBooks accounts have no matching alias: 3000 Member Equity", {status: 400}),
        });
        await store.commitStage("http://engine.test", "s1");

        expect(store.commitView).toBe("error");
        expect(store.commitError?.message).toMatch(/3000 Member Equity/);
    });

    it("outlives the shared 30s request timeout — a bulk write of thousands of rows is not a hung connection", async () => {
        // The exact shape `client.test.ts`'s own "passes an abort signal to
        // fetch and fails a response that never arrives" test uses for
        // REQUEST_TIMEOUT_MS, aimed at this route's own, longer deadline.
        vi.useFakeTimers();
        vi.resetModules();
        const fetchMock = vi.fn().mockImplementation((url: string, init?: RequestInit) => {
            if ((url as string).endsWith("/version")) return Promise.resolve(json("1.52"));
            return new Promise((_resolve, reject) => {
                init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")), {once: true});
            });
        });
        vi.stubGlobal("fetch", fetchMock);
        const {settings} = await import("#lib/stores/settings.svelte.js");
        await settings.setServerUrl("http://engine.test");
        const {qbJournalStore, QB_JOURNAL_COMMIT_TIMEOUT_MS} = await import("./qbJournalStore.svelte");
        const {REQUEST_TIMEOUT_MS} = await import("#lib/api/client.js");

        const pending = qbJournalStore.commitStage("http://engine.test", "s1");
        // Past the shared 30s default: a hung connection would already have
        // been aborted by now under the old, shared timeout. This route must
        // still be waiting.
        await vi.advanceTimersByTimeAsync(REQUEST_TIMEOUT_MS + 1);
        expect(qbJournalStore.commitView).not.toBe("error");

        // Past ITS OWN, longer deadline: still fails closed eventually,
        // rather than hanging forever.
        await vi.advanceTimersByTimeAsync(QB_JOURNAL_COMMIT_TIMEOUT_MS - REQUEST_TIMEOUT_MS + 1);
        await pending;
        expect(qbJournalStore.commitView).toBe("error");

        vi.useRealTimers();
    });
});

describe("UNIT qbJournalStore — answers, checks and presses that cross", () => {
    const URL = "http://engine.test";
    const GARDEN = bookSource("Garden", {group: "check", check: {reason: "name-suggests-other", message: "Is it?"}});
    const NAMES = {...PREVIEW_MAPPED, canKeep: true, sources: [GARDEN]};

    /** The preview as the engine answers it: in the mode it is asked for, with how many answers it was given as its count. */
    const engine = (body: unknown): unknown => {
        const {mode, mapping} = body as {mode?: string; mapping?: Record<string, unknown>};
        return {...NAMES, mode: mode ?? "rename", transactionCount: Object.keys(mapping ?? {}).length};
    };
    const commits = (mock: ReturnType<typeof vi.fn>): unknown[] =>
        calls(mock).flatMap(([url, init]) => (url.endsWith("/commit") ? [JSON.parse(init?.body as string) as unknown] : []));

    it("imports once however often Import is pressed", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": engine, "/api/import/qb-journal/commit": COMMIT});
        await store.ensurePreview(URL, "s1");
        store.answer(URL, "s1", ["Garden"], {account: "expenses:garden"});
        const first = store.commitStage(URL, "s1");
        expect(store.committing).toBe(true);
        await Promise.all([first, store.commitStage(URL, "s1")]);
        expect(commits(fetchMock)).toHaveLength(1);
        expect(store.committing).toBe(false);
    });

    it("keeps the names when that is chosen while an answer is being checked, and imports them so", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": engine, "/api/import/qb-journal/commit": COMMIT});
        await store.ensurePreview(URL, "s1");
        store.answer(URL, "s1", ["Garden"], {account: "expenses:garden"});
        const switched = store.setMode(URL, "s1", "keep");
        await store.commitStage(URL, "s1");
        await switched;
        expect(store.mode).toBe("keep");
        expect(commits(fetchMock)[0]).toMatchObject({mode: "keep"});
        expect(store.checking).toBe(false);
    });

    it("ends in the mode chosen last", async () => {
        const {store} = await freshStore({"/api/import/qb-journal/s1/preview": engine});
        await store.ensurePreview(URL, "s1");
        const kept = store.setMode(URL, "s1", "keep");
        await Promise.all([kept, store.setMode(URL, "s1", "rename")]);
        expect(store.mode).toBe("rename");
    });

    it("doesn't put older counts back when a quiet re-read is overtaken by an answer", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": engine});
        await store.ensurePreview(URL, "s1");
        const answerAsUsual = fetchMock.getMockImplementation() as (url: string, init?: RequestInit) => Promise<Response>;
        let release = (): void => {};
        fetchMock.mockImplementationOnce((url: string, init?: RequestInit) => new Promise((done) => (release = () => done(answerAsUsual(url, init)))));
        const quiet = store.refreshPreviewQuietly(URL, "s1");
        await vi.waitFor(() => expect(calls(fetchMock).filter(([url]) => url.endsWith("/preview"))).toHaveLength(2));
        store.answer(URL, "s1", ["Garden"], {account: "expenses:garden"});
        await store.settled();
        expect(store.preview?.transactionCount).toBe(1);
        release();
        await quiet;
        expect(store.preview?.transactionCount).toBe(1);
    });

    it("sends both corrections of a record that had two faults", async () => {
        const asked: unknown[] = [];
        const problem = {id: "p-1", line: 4, account: "Everyday", text: "Dsomeday", reason: "no date", fix: "date", amount: null, reconciled: false};
        const {store} = await freshStore({
            "/s1/preview": (body: {fixes?: {date?: string; amount?: string}[]}) => {
                asked.push(body.fixes);
                const fix = body.fixes?.[0];
                const problems = fix?.date === undefined ? [problem] : fix.amount === undefined ? [{...problem, reason: "no amount", fix: "amount"}] : [];
                return {...PREVIEW_MAPPED, problems, problemCount: problems.length};
            },
        });
        await store.ensurePreview(URL, "s1");
        store.fix(URL, "s1", {id: "p-1", date: "2025-02-12"});
        await store.settled();
        expect(store.problems.map(({state, problem: {reason}}) => [state, reason])).toEqual([["open", "no amount"]]);
        store.fix(URL, "s1", {id: "p-1", amount: "-12.50"});
        await store.settled();
        expect(store.problems.map(({state}) => state)).toEqual(["fixed"]);
        expect(asked.at(-1)).toEqual([{id: "p-1", date: "2025-02-12", amount: "-12.50"}]);
    });

    it("asks about the answers again when Import is pressed after that failed", async () => {
        const {store, fetchMock} = await freshStore({"/s1/preview": engine, "/api/import/qb-journal/commit": COMMIT});
        await store.ensurePreview(URL, "s1");
        const down = (): Promise<Response> => Promise.resolve(new Response("busy", {status: 500}));
        fetchMock.mockImplementationOnce(down);
        store.answer(URL, "s1", ["Garden"], {account: "expenses:garden"});
        await store.settled();
        expect(store.answerError).not.toBeNull();
        await store.commitStage(URL, "s1");
        expect(store.answerError).toBeNull();
        expect(commits(fetchMock)).toHaveLength(1);
    });

    it("reads the preview again when the journal moved on while one was being read", async () => {
        const {store, fetchMock} = await freshStore({"/s1/preview": engine});
        await store.ensurePreview(URL, "s1");
        await store.followJournal(URL, "s1", "g1");
        const loading = store.refreshPreview(URL, "s1");
        await store.followJournal(URL, "s1", "g2");
        await loading;
        expect(calls(fetchMock).filter(([url]) => url.endsWith("/preview"))).toHaveLength(3);
    });

    it("leaves the next file's choices alone when an import ends after it was opened", async () => {
        const {store, fetchMock} = await freshStore({
            "/s1/preview": engine,
            "/s2/preview": {...PREVIEW_CONFLICTS, stageId: "s2"},
            "/api/import/qb-journal/commit": COMMIT,
        });
        await store.ensurePreview(URL, "s1");
        const asUsual = fetchMock.getMockImplementation() as (url: string, init?: RequestInit) => Promise<Response>;
        let release = (): void => {};
        fetchMock.mockImplementationOnce((url: string, init?: RequestInit) => new Promise((done) => (release = () => done(asUsual(url, init)))));
        const importing = store.commitStage(URL, "s1");
        await vi.waitFor(() => expect(commits(fetchMock)).toHaveLength(1));
        await store.ensurePreview(URL, "s2");
        store.setUpdateAll(true);
        const chosen = store.updateCount;
        expect(chosen).toBeGreaterThan(0);
        release();
        await importing;
        expect(store.updateCount).toBe(chosen);
    });

    it("doesn't import what it couldn't show after the file was read again", async () => {
        const table: Record<string, unknown> = {"/s1/preview": engine, "/api/import/qb-journal/s1": {stageId: "s1"}, "/commit": COMMIT};
        const {store, fetchMock} = await freshStore(table);
        await store.ensurePreview(URL, "s1");
        const asUsual = fetchMock.getMockImplementation() as (url: string, init?: RequestInit) => Promise<Response>;
        fetchMock.mockImplementation((url: string, init?: RequestInit) =>
            url.endsWith("/preview") ? Promise.resolve(new Response("busy", {status: 500})) : asUsual(url, init)
        );
        expect(await store.reread(URL, "s1", new File(["!Type:Bank"], "a.qif"))).toBe("refused");
        await store.commitStage(URL, "s1");
        expect(commits(fetchMock)).toHaveLength(0);
        expect(store.answerError).not.toBeNull();
    });

    it("reads the first entries again after a failure, when it is asked to", async () => {
        const table: Record<string, unknown> = {"/s1/preview": engine, "/s1/entries": new Response("busy", {status: 500})};
        const {store} = await freshStore(table);
        await store.ensurePreview(URL, "s1");
        await store.loadSample(URL);
        expect(store.sampleEntries).toBe("failed");
        table["/s1/entries"] = {total: 1, entries: [qbStagedTxnWire(txnFixture(1, "Office supplies"), "1042")]};
        const {settings} = await import("#lib/stores/settings.svelte.js");
        expect(settings.serverUrl).toBe(URL);
        vi.stubGlobal("fetch", routes({"/version": "1.52", ...table}));
        await store.loadSample(URL);
        expect(store.sampleEntries).toHaveLength(1);
    });
});

describe("UNIT qbJournalStore — the post-commit re-sort", () => {
    it("reports how many transactions moved for the file that was sorted", async () => {
        const {store} = await freshStore({"/api/import/sort": {moved: 3}});
        await store.resortFile("http://engine.test", "main.journal");

        expect(store.sortMovedFor("main.journal")).toBe(3);
        expect(store.sortErrorFor("main.journal")).toBeNull();
        expect(store.sortingJournalId).toBeNull();
    });

    it("reports a failed re-sort as an error, without throwing", async () => {
        const {store} = await freshStore({"/api/import/sort": new Response("boom", {status: 500})});

        await store.resortFile("http://engine.test", "main.journal");

        expect(store.sortErrorFor("main.journal")).not.toBeNull();
        expect(store.sortMovedFor("main.journal")).toBeNull();
    });
});

describe("UNIT qbJournalStore — review edits", () => {
    const REVIEWED = {op: "setTxnTag", name: "reviewed", value: "2026-10-30"} as const;
    const PREVIEW_STAGED = {...PREVIEW_MAPPED, review: {all: 1, unknown: 1}};
    const ENTRIES = {total: 1, entries: [qbStagedTxnWire(txnFixture(1, "Office supplies"), "1042")]};
    const STAGED = {"/api/import/qb-journal/s1/preview": PREVIEW_STAGED, "/api/import/qb-journal/s1/entries": ENTRIES};

    /** The bodies of every request for entries, in order. */
    const asked = (mock: ReturnType<typeof vi.fn>): unknown[] =>
        calls(mock).flatMap(([url, init]) => (url.endsWith("/entries") ? [JSON.parse(init?.body as string) as unknown] : []));

    it("reads the entries of a run a page at a time, and none with the preview", async () => {
        const {store, fetchMock} = await freshStore(STAGED);
        await store.ensurePreview("http://engine.test", "s1");
        expect(asked(fetchMock)).toEqual([]);
        fetchMock.mockImplementation((url: string, init?: RequestInit) => {
            if (!url.endsWith("/entries")) return Promise.resolve(new Response("no route", {status: 404}));
            const {offset} = JSON.parse(init?.body as string) as {offset: number};
            return Promise.resolve(json({total: 2, entries: [qbStagedTxnWire(txnFixture(offset + 1, "Office supplies"), `10${offset}`)]}));
        });
        const entries = await store.entriesFor("http://engine.test", "unknowns");
        expect(entries?.map((txn) => txn.ref)).toEqual([
            {kind: "qb", id: "100"},
            {kind: "qb", id: "101"},
        ]);
        expect(asked(fetchMock)).toEqual([
            {mode: "rename", show: "unknown", offset: 0, limit: 1000},
            {mode: "rename", show: "unknown", offset: 1, limit: 1000},
        ]);
        expect(store.reviewLoading).toBe(false);
    });

    it("says why the entries of a run could not be read", async () => {
        const {store} = await freshStore({...STAGED, "/api/import/qb-journal/s1/entries": new Response("the journal can't be read", {status: 500})});
        await store.ensurePreview("http://engine.test", "s1");
        expect(await store.entriesFor("http://engine.test", "all")).toBeNull();
        expect(store.reviewError).not.toBeNull();
        expect(store.reviewLoading).toBe(false);
    });

    it("reads the export's version of the conflicts shown whole, once for each preview", async () => {
        const {store, fetchMock} = await freshStore(STAGED);
        await store.ensurePreview("http://engine.test", "s1");
        expect(store.exportTxn("1042")).toBeNull();
        await store.loadExportTxns("http://engine.test", ["1042", "7"]);
        await store.loadExportTxns("http://engine.test", ["1042", "7"]);
        expect(asked(fetchMock)).toEqual([{mode: "rename", show: "all", ids: ["1042", "7"], offset: 0, limit: 1000}]);
        expect(store.exportTxn("1042")?.description).toBe("Office supplies");
        expect(store.exportTxn("7")).toBeNull();
        await store.refreshPreview("http://engine.test", "s1");
        expect(store.exportTxn("1042")).toBeNull();
    });

    it("sends overrides by Trans # and journal edits with the commit, then forgets them", async () => {
        const {store, fetchMock} = await freshStore({
            ...STAGED,
            "/api/import/qb-journal/commit": {...COMMIT, overrides: 1, journalEdited: 1},
        });
        await store.ensurePreview("http://engine.test", "s1");
        const card = (await store.entriesFor("http://engine.test", "all"))?.[0];
        if (card === undefined) throw new Error("no card");
        store.reviewSink.stage({overrides: [{item: card, ops: [REVIEWED]}], journalEdits: [{index: 7, fingerprint: "j7", ops: [REVIEWED]}]});
        expect(store.overrideCount).toBe(1);
        await store.commitStage("http://engine.test", "s1");
        expect(bodyOf(fetchMock, "/api/import/qb-journal/commit")).toEqual({
            stageId: "s1",
            mode: "rename",
            overrides: [{id: "1042", fingerprint: "qb-1042", ops: [REVIEWED]}],
            journalEdits: [{index: 7, fingerprint: "j7", ops: [REVIEWED]}],
        });
        expect(store.commitResult?.journalEdited).toBe(1);
        expect(store.overrideCount).toBe(0);
        expect(store.journalEditCount).toBe(0);
    });

    it("replays the held overrides when the preview is rebuilt", async () => {
        const {store} = await freshStore(STAGED);
        await store.ensurePreview("http://engine.test", "s1");
        const card = (await store.entriesFor("http://engine.test", "all"))?.[0];
        if (card === undefined) throw new Error("no card");
        store.reviewSink.stage({overrides: [{item: card, ops: [REVIEWED]}], journalEdits: []});
        // An alias save rebuilt the transaction: same Trans #, new text.
        const rebuilt = routes({
            ...STAGED,
            "/version": "1.52",
            "/api/import/qb-journal/s1/entries": {total: 1, entries: [qbStagedTxnWire(txnFixture(1, "Office supplies"), "1042", {fingerprint: "qb-1042-b"})]},
        });
        vi.stubGlobal("fetch", rebuilt);
        await store.refreshPreview("http://engine.test", "s1");
        expect(asked(rebuilt)).toEqual([{mode: "rename", show: "all", ids: ["1042"], offset: 0, limit: 1000}]);
        expect(store.overrides.map((override) => override.fingerprint)).toEqual(["qb-1042-b"]);
        expect(store.lastReplay?.kept).toHaveLength(1);
    });

    it("keeps the held overrides when the entries can't be read after a rebuild", async () => {
        const {store} = await freshStore(STAGED);
        await store.ensurePreview("http://engine.test", "s1");
        const card = (await store.entriesFor("http://engine.test", "all"))?.[0];
        if (card === undefined) throw new Error("no card");
        store.reviewSink.stage({overrides: [{item: card, ops: [REVIEWED]}], journalEdits: []});
        vi.stubGlobal("fetch", routes({"/version": "1.52", "/api/import/qb-journal/s1/preview": PREVIEW_STAGED}));
        await store.refreshPreview("http://engine.test", "s1");
        expect(store.overrideCount).toBe(1);
    });
});

describe("UNIT qbJournalStore — following the journal", () => {
    it("reads the preview again when the journal's generation moves on, not on the first sighting", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS});
        await store.ensurePreview("http://engine.test", "s1");
        const reads = (): number => calls(fetchMock).filter(([url]) => url.endsWith("/qb-journal/s1/preview")).length;

        await store.followJournal("http://engine.test", "s1", "g1");
        expect(reads()).toBe(1);
        await store.followJournal("http://engine.test", "s1", "g1");
        expect(reads()).toBe(1);
        await store.followJournal("http://engine.test", "s1", "g2");
        expect(reads()).toBe(2);
    });

    it("keeps the preview on screen when a re-read it was not asked for fails", async () => {
        const {store, fetchMock} = await freshStore({"/api/import/qb-journal/s1/preview": PREVIEW_CONFLICTS});
        await store.ensurePreview("http://engine.test", "s1");
        await store.followJournal("http://engine.test", "s1", "g1");
        fetchMock.mockImplementation((url: string) => Promise.resolve(url.endsWith("/version") ? json("1.52") : new Response("down", {status: 500})));
        await store.followJournal("http://engine.test", "s1", "g2");
        expect(store.previewView).toBe("data");
        expect(store.preview?.idMatches?.conflictingTotal).toBe(2);
    });
});

// ---------------------------------------------------------------------------
// Naming mode, kept-account types, and the Account List
// ---------------------------------------------------------------------------

const PREVIEW_KEEP = {
    ...PREVIEW_UNMAPPED,
    mode: "keep",
    defaultMode: "keep",
    canKeep: true,
    keep: {
        accounts: [
            {
                source: "3000 Member Equity",
                name: "3000 Member Equity",
                parentOnly: false,
                type: "E",
                typeSource: "number",
                qbType: null,
                detailType: null,
                tags: [],
                note: "",
            },
            {
                source: "Riverbank BUSINESS CHECKING (0002)",
                name: "Riverbank BUSINESS CHECKING (0002)",
                parentOnly: false,
                type: null,
                typeSource: null,
                qbType: null,
                detailType: null,
                tags: [],
                note: "",
            },
        ],
        declared: [],
        aliased: 0,
        sanitized: [],
    },
};

const PREVIEW_KEEP_DONE = {...PREVIEW_MAPPED, mode: "keep", defaultMode: "keep", canKeep: true, keep: {accounts: [], declared: [], aliased: 0, sanitized: []}};

describe("UNIT qbJournalStore — naming mode", () => {
    it("reads the same stage again in the other mode", async () => {
        const {store} = await freshStore({
            "/api/import/qb-journal/s1/preview": ({mode}: {mode?: string}) =>
                mode === "keep" ? PREVIEW_KEEP : {...PREVIEW_UNMAPPED, mode: "rename", defaultMode: "rename", canKeep: true},
        });
        await store.ensurePreview("http://engine.test", "s1");
        expect(store.mode).toBe("rename");

        await store.setMode("http://engine.test", "s1", "keep");

        expect(store.mode).toBe("keep");
        expect(store.preview?.keep?.accounts).toHaveLength(2);
    });

    it("keeps each mode's answers to itself", async () => {
        const asked: {mode?: string; mapping?: Record<string, unknown>}[] = [];
        const {store} = await freshStore({
            "/api/import/qb-journal/s1/preview": (body: {mode?: string; mapping?: Record<string, unknown>}) => {
                asked.push(body);
                return body.mode === "rename"
                    ? {
                          ...PREVIEW_UNMAPPED,
                          mode: "rename",
                          defaultMode: "keep",
                          canKeep: true,
                          sources: PREVIEW_UNMAPPED.unmappedAccounts.map((name) => bookUnmapped(name)),
                      }
                    : PREVIEW_KEEP;
            },
        });
        await store.ensurePreview("http://engine.test", "s1");
        store.setType("http://engine.test", "s1", "3000 Member Equity", "E");

        // A kept name is not an account of the user's: renaming begins with nothing said.
        await store.setMode("http://engine.test", "s1", "rename");
        expect(asked.at(-1)).not.toHaveProperty("mapping");

        store.answer("http://engine.test", "s1", [PREVIEW_UNMAPPED.unmappedAccounts[0]], {account: "equity:opening"});
        await store.setMode("http://engine.test", "s1", "keep");
        expect(JSON.stringify(asked.at(-1))).not.toContain("equity:opening");
        // And they are still there on the way back.
        await store.setMode("http://engine.test", "s1", "rename");
        expect(asked.at(-1)?.mapping).toEqual({[PREVIEW_UNMAPPED.unmappedAccounts[0]]: {account: "equity:opening"}});
    });

    it("commits in the mode the preview was built in", async () => {
        const {store, fetchMock} = await freshStore({
            "/api/import/qb-journal/s1/preview": PREVIEW_KEEP_DONE,
            "/api/import/qb-journal/commit": COMMIT,
        });
        await store.ensurePreview("http://engine.test", "s1");
        await store.commitStage("http://engine.test", "s1");
        expect(bodyOf(fetchMock, "/api/import/qb-journal/commit")).toEqual({stageId: "s1", mode: "keep"});
    });
});

describe("UNIT qbJournalStore — the Account List", () => {
    it("uploads the list's bytes under its name, then reads the preview again", async () => {
        const {store, fetchMock} = await freshStore({
            "/api/import/qb-journal/s1/preview": PREVIEW_KEEP,
            "/api/import/qb-journal/s1/account-list": {fileName: "account-list.csv", accounts: 3},
        });
        await store.ensurePreview("http://engine.test", "s1");
        const file = new File(["Account #,Account Name,Type\n"], "account-list.csv", {type: "text/csv"});

        expect(await store.uploadList("http://engine.test", "s1", file)).toBe(true);

        const call = calls(fetchMock).find(([url]) => url.endsWith("/account-list"));
        expect(call?.[1]?.method).toBe("POST");
        expect(new Headers(call?.[1]?.headers).get("X-Ledgeline-Filename")).toBe("account-list.csv");
        expect(store.listError).toBeNull();
        expect(calls(fetchMock).filter(([url]) => url.endsWith("/qb-journal/s1/preview")).length).toBe(2);
    });

    it("reports a file that is not an Account List", async () => {
        const {store} = await freshStore({
            "/api/import/qb-journal/s1/preview": PREVIEW_KEEP,
            "/api/import/qb-journal/s1/account-list": new Response("no Account List header row", {status: 400}),
        });
        await store.ensurePreview("http://engine.test", "s1");
        const file = new File(["a,b\n"], "notes.csv");
        expect(await store.uploadList("http://engine.test", "s1", file)).toBe(false);
        expect(store.listError).toMatch(/Account List/);
    });
});
