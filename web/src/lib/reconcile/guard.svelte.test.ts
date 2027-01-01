// The question asked before a change reaches a reconciled period, driven
// through the store every edit goes through: what asks, what never asks, and
// what each answer writes.

import {render, screen, waitFor} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {LedgelineApi, type WireEditOp} from "#lib/api/native.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, journalInfoBody} from "#lib/testing/fakeEngine.js";
import {affectedWire} from "#lib/testing/reconcileFixture.js";
import {queueItemWire, reviewTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {guard, importAsking} from "./guard.svelte";
import ChangeGuard from "./ui/ChangeGuard.svelte";

const goto = vi.fn();
vi.mock("$app/navigation", () => ({goto: (...args: unknown[]) => goto(...args)}));

const TXN = {...txnFixture(5, "Pier 9", "expenses:food", "2026-03-10"), status: "cleared" as const};

interface Sent {
    method: string;
    path: string;
    query: string;
    body: unknown;
}
let sent: Sent[] = [];

/** An engine whose `check` answers `checked`, with entry 5 `reconciled`. */
async function connect(checked: Record<string, unknown> | number, everReconciled = true): Promise<void> {
    await connectFakeEngine();
    sent = [];
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input));
        const method = init?.method ?? "GET";
        const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
        const json = (answer: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(answer), {status}));
        if (method !== "GET") sent.push({method, path: url.pathname, query: url.search, body});
        if (url.pathname === "/api/journal") return json(journalInfoBody({generation: `g-${everReconciled}`, reconciled: everReconciled}));
        if (url.pathname === "/api/diagnostics") return json({count: 0, maxSeverity: null, diagnostics: []});
        if (url.pathname === "/api/review/item/5") return json({generation: "fake-1", item: {...queueItemWire(TXN), reconciled: true}});
        if (url.pathname.startsWith("/api/review/item/")) return Promise.resolve(new Response("there is no transaction 6", {status: 404}));
        if (url.pathname === "/api/reconcile/check")
            return typeof checked === "number" ? Promise.resolve(new Response("it broke", {status: checked})) : json(checked);
        if (url.pathname === "/api/reconcile/absorb") return json({generation: "fake-2", index: 5, edited: [reviewTxnWire(TXN)], undo: null});
        if (url.pathname === "/api/transactions/batch") return json({generation: "fake-2", edited: [reviewTxnWire(TXN)]});
        if (url.pathname === "/api/transactions/5") return json(method === "DELETE" ? {deletedIndex: 5, remaining: 4} : {index: 5, transaction: {}});
        if (url.pathname === "/api/transactions") return json({index: 9, transaction: {}}, 201);
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    await journal.refresh({force: true});
}

const reaches = (overrides: Record<string, unknown> = {}, affected: Record<string, unknown> = {}) => ({
    affected: [affectedWire(affected)],
    canSetAside: true,
    why: null,
    ...overrides,
});
const clear = {affected: [], canSetAside: false, why: null};
const written = () => sent.filter((request) => request.path !== "/api/reconcile/check").map((request) => `${request.method} ${request.path}`);
const batch = (...ops: WireEditOp[]) => editing.batch([{index: 5, fingerprint: "fp", ops}]);
const dialog = () => screen.findByTestId("reconciled-guard");

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

beforeEach(() => {
    // Dates of another year are shown with it, so the clock stays in the fixtures' year.
    vi.setSystemTime(new Date(2026, 11, 5, 12));
    goto.mockClear();
    render(ChangeGuard);
});
afterEach(() => {
    if (guard.question !== null) guard.answer("cancel");
    vi.unstubAllGlobals();
    vi.useRealTimers();
    keymap.reset();
});

describe("COMPONENT the guard on a reconciled period", () => {
    it("never asks about a payee, a note, a code or a tag, and does not even check", async () => {
        await connect(reaches());
        const result = await batch(
            {op: "setDescription", description: "Pier Nine"},
            {op: "setTxnComment", comment: "lunch"},
            {op: "setCode", code: "12"},
            {op: "setTxnTag", name: "trip", value: "coast"}
        );
        expect(result.ok).toBe(true);
        expect(sent.map((request) => request.path)).toEqual(["/api/transactions/batch"]);
        expect(guard.question).toBeNull();
    });

    it("asks about the one tag that is the statement's own balance, changed or taken off", async () => {
        await connect(reaches({canSetAside: false}));
        for (const value of ["699.00", null]) {
            const saving = batch({op: "setTxnTag", name: "statement", value});
            expect((await dialog()).textContent).toContain("March is already reconciled");
            await press("Escape");
            expect(await saving).toMatchObject({ok: false, failure: {kind: "cancelled"}});
        }
        expect(written()).toEqual([]);
    });

    it("saves at once when the change reaches no statement, a category for instance", async () => {
        await connect(clear);
        const result = await batch({op: "setPostingAccount", posting: 0, account: "expenses:fun"});
        expect(result.ok).toBe(true);
        expect(written()).toEqual(["POST /api/transactions/batch"]);
    });

    it("asks the engine nothing in a journal nobody has reconciled", async () => {
        await connect(reaches(), false);
        expect((await batch({op: "setDate", date: "2026-03-20"})).ok).toBe(true);
        expect((await editing.remove(TXN)).ok).toBe(true);
        expect(sent.map((request) => request.path)).toEqual(["/api/transactions/batch", "/api/transactions/5"]);
    });

    it("keeps a late entry for the next statement when it wasn't on this one", async () => {
        await connect(reaches());
        const saving = batch({op: "setDate", date: "2026-03-20"});
        const box = await dialog();
        expect(box.textContent).toContain("March is already reconciled");
        expect(box.textContent).toContain("Checking through March 31, off by $9.00");
        // The first answer has focus, so Enter is one press away.
        expect(document.activeElement?.getAttribute("data-choice")).toBe("setAside");
        await press("n");
        const result = await saving;
        expect(result).toMatchObject({ok: true, value: {edited: [{txn: {index: 5}}]}});
        expect(written()).toEqual(["POST /api/reconcile/absorb"]);
        expect(sent.at(-1)?.body).toEqual({change: {edits: [{index: 5, fingerprint: "fp", ops: [{op: "setDate", date: "2026-03-20"}]}]}});
        expect(screen.queryByTestId("reconciled-guard")).toBeNull();
    });

    it("saves and opens the statement again when it was on it", async () => {
        await connect(reaches());
        const adding = editing.add({date: "2026-03-20", description: "Late", postings: []});
        await dialog();
        await press("y");
        expect(await adding).toEqual({ok: true, value: 9});
        expect(written()).toEqual(["POST /api/transactions"]);
        await waitFor(() => expect(goto).toHaveBeenCalledWith("/reconcile?account=assets%3Abank%3Achecking&commodity=%24&date=2026-03-31&reopen=1"));
    });

    it("writes nothing and reports nothing when the user backs out", async () => {
        await connect(reaches());
        const deleting = editing.remove(TXN);
        const box = await dialog();
        expect(box.textContent).toContain("Deleting this");
        await press("Escape");
        const result = await deleting;
        expect(result).toMatchObject({ok: false, failure: {kind: "cancelled"}});
        expect(written()).toEqual([]);
        if (!result.ok) editing.reportFailure(result.failure);
        expect(editing.notice).toBeNull();
    });

    it("says what goes wrong, not the engine's refusal, when the statement can be checked again", async () => {
        await connect(reaches({canSetAside: false, why: "nothing was written: it would have changed what is on the checking statement of Mar 31, 2026"}));
        const deleting = editing.remove(TXN);
        const box = await dialog();
        expect(box.textContent).toContain("Without this, the entries you ticked no longer add up to the statement.");
        expect(box.textContent).not.toContain("nothing was written");
        expect([...box.querySelectorAll("[data-choice]")].map((choice) => choice.getAttribute("data-choice"))).toEqual(["reopen"]);
        expect(screen.getByTestId("guard-cancel").textContent).toContain("Don't delete");
        await press("Escape");
        await deleting;
    });

    it("says why when neither can be done, and still lets the user save", async () => {
        await connect(reaches({canSetAside: false, why: "This entry closed the statement."}, {newest: false}));
        const deleting = editing.remove(TXN);
        const box = await dialog();
        expect(box.textContent).toContain("This entry closed the statement.");
        expect([...box.querySelectorAll("[data-choice]")].map((choice) => choice.getAttribute("data-choice"))).toEqual(["save"]);
        await press("s");
        expect((await deleting).ok).toBe(true);
        expect(written()).toEqual(["DELETE /api/transactions/5"]);
    });

    it("deletes the text it asked about, however long the question stood open", async () => {
        await connect(reaches({canSetAside: false}));
        const deleting = editing.remove({index: 5, fingerprint: "fp-seen"});
        await dialog();
        await press("y");
        expect((await deleting).ok).toBe(true);
        expect(sent.map((request) => [request.path, request.query])).toEqual([
            ["/api/reconcile/check", ""],
            ["/api/transactions/5", "?fingerprint=fp-seen"],
        ]);
        expect(sent[0].body).toEqual({change: {delete: {index: 5, fingerprint: "fp-seen"}}});
    });

    it("writes nothing when another entry has the row's number by now", async () => {
        await connect(clear);
        const row = {...TXN, description: "Opening balance"};
        expect(await editing.remove(row)).toMatchObject({ok: false, failure: {kind: "conflict"}});
        expect(await editing.setStatus(row, "cleared", "pending", false)).toMatchObject({ok: false, failure: {kind: "conflict"}});
        expect(sent).toEqual([]);
        editing.clearConflict();
    });

    it("says the books changed when the row is gone, and goes on editing", async () => {
        await connect(clear);
        const row = {...TXN, index: 6};
        expect(await editing.remove(row)).toMatchObject({ok: false, failure: {kind: "conflict"}});
        expect(await editing.setStatus(row, "cleared", "pending", false)).toMatchObject({ok: false, failure: {kind: "conflict"}});
        expect(sent).toEqual([]);
        editing.clearConflict();
    });

    it("sends the row's text with a new mark, once for two presses", async () => {
        await connect(clear);
        const both = await Promise.all([editing.setStatus(TXN, "cleared", "pending", false), editing.setStatus(TXN, "cleared", "pending", false)]);
        expect(both.map((result) => result.ok)).toEqual([true, true]);
        expect(sent.map((request) => `${request.method} ${request.path}${request.query}`)).toEqual(["PATCH /api/transactions/5?fingerprint=fp-5-0"]);
    });

    it("stops when it can't find out, rather than saving unasked", async () => {
        await connect(500);
        const result = await batch({op: "setDate", date: "2026-03-20"});
        expect(result).toMatchObject({ok: false, failure: {kind: "server"}});
        expect(written()).toEqual([]);
    });

    it("saves as before on an engine that can't reconcile", async () => {
        await connect(404);
        expect((await batch({op: "setDate", date: "2026-03-20"})).ok).toBe(true);
        expect(written()).toEqual(["POST /api/transactions/batch"]);
    });
});

describe("COMPONENT the mark of a reconciled entry", () => {
    it("asks before taking it off, and not when putting it back", async () => {
        await connect(clear);
        const taking = editing.setStatus(TXN, "cleared", "unmarked", true);
        expect((await dialog()).textContent).toContain("This entry is reconciled");
        await press("Escape");
        expect(await taking).toMatchObject({ok: false, failure: {kind: "cancelled"}});
        expect(written()).toEqual([]);
        expect((await editing.setStatus(TXN, "pending", "cleared", true)).ok).toBe(true);
        expect((await editing.setStatus(TXN, "cleared", "unmarked", false)).ok).toBe(true);
        expect(guard.question).toBeNull();
    });

    it("asks from the review card too, where the mark is one edit among others", async () => {
        await connect(clear);
        const saving = batch({op: "setStatus", status: "unmarked"}, {op: "setDescription", description: "Pier"});
        await dialog();
        await press("c");
        expect((await saving).ok).toBe(true);
        expect(written()).toEqual(["POST /api/transactions/batch"]);
    });
});

describe("COMPONENT an import that changes a reconciled period", () => {
    const QUESTION =
        "This changes entries in a period you have already reconciled: checking through Jan 12, 2026, and it won't match its statement until you have put it right.";

    /** A whole-book import's commit, refused until it says `intoReconciled`. */
    async function connectImport(): Promise<unknown[]> {
        await connectFakeEngine();
        const bodies: unknown[] = [];
        vi.stubGlobal("fetch", (_input: RequestInfo | URL, init?: RequestInit) => {
            const body = JSON.parse(String(init?.body)) as {intoReconciled?: boolean};
            bodies.push(body);
            return Promise.resolve(
                body.intoReconciled === true ? new Response(JSON.stringify({done: true}), {status: 200}) : new Response(QUESTION, {status: 422})
            );
        });
        return bodies;
    }
    const importing = () => {
        const api = new LedgelineApi(FAKE_ENGINE);
        return importAsking((intoReconciled) => api.qbJournalCommit({stageId: "s1", ...intoReconciled}));
    };

    it("asks in the engine's words, and imports once told to", async () => {
        const bodies = await connectImport();
        const done = importing();
        expect((await dialog()).textContent).toContain(QUESTION);
        await press("i");
        expect(await done).toEqual({done: true});
        expect(bodies).toEqual([{stageId: "s1"}, {stageId: "s1", intoReconciled: true}]);
    });

    it("imports nothing when the user backs out, and says so", async () => {
        const bodies = await connectImport();
        const done = importing().catch((error: Error) => error.message);
        await dialog();
        await press("Escape");
        expect(await done).toBe("Nothing was imported.");
        expect(bodies).toHaveLength(1);
    });
});
