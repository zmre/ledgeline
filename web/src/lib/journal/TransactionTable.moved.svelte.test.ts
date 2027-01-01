// Edits on rows whose journal changes underneath. A write addresses its
// transaction by index, so an entry added earlier moves another one under the
// open field or the armed delete: neither may land on it. A separate file: the
// keymap, the journal and its view are module singletons.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import {summaryBody, wireRow} from "#lib/testing/journalViewFixture.js";
import {transferHalf} from "#lib/testing/matchFixture.js";
import {queueItemWire, reviewTxnWire} from "#lib/testing/reviewFixture.js";
import {quickEdit} from "./quickEdit.svelte";
import TransactionTable from "./TransactionTable.svelte";

const FILTER = {from: null, to: null, accounts: new Set<string>(), query: ""};
const foodsTxn = (index: number) => transferHalf(index, "2026-11-02", "Whole Foods", "expenses:groceries", 8412);
const foods = (index: number) => wireRow(foodsTxn(index));
const rent = (index: number) => wireRow(transferHalf(index, "2026-11-01", "Rent", "expenses:rent", 150000));
const gas = (index: number) => wireRow(transferHalf(index, "2026-10-30", "Gas", "expenses:car", 4000));

let rows: ReturnType<typeof wireRow>[] = [];
let generation = "g1";
let writes: string[] = [];

/** The journal as it now is: what the poll would bring. */
async function serve(next: typeof rows, at: string): Promise<void> {
    rows = next;
    generation = at;
    await journal.refresh({force: true});
    journalView.sync(FAKE_ENGINE, generation, FILTER);
    await vi.waitFor(() => {
        if (journalView.total !== next.length || journalView.rowAt(0)?.txn.index !== next[0]?.index) throw new Error("not loaded");
    });
    await tick();
}

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

beforeEach(async () => {
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
    writes = [];
    await connectFakeEngine();
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const path = new URL(String(input)).pathname;
        const method = init?.method ?? "GET";
        const json = (body: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(body), {status}));
        if (path.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (path.endsWith("/api/review/item/2")) return json({generation, item: queueItemWire(foodsTxn(2))});
        if (path.endsWith("/api/transactions/batch")) {
            writes.push(`${method} ${path} ${String(init?.body)}`);
            return json({generation, edited: [reviewTxnWire(foodsTxn(2))]});
        }
        if (method === "PATCH" || method === "DELETE") {
            writes.push(`${method} ${path}`);
            return Promise.resolve(new Response(null, {status: 204}));
        }
        if (path.endsWith("/api/journal")) return json({...FAKE_JOURNAL_INFO, generation});
        if (path.endsWith("/api/diagnostics")) return json({count: 0, maxSeverity: null, diagnostics: []});
        if (path.endsWith("/api/journal/rows")) return json({generation, total: rows.length, offset: 0, rows});
        if (path.endsWith("/api/journal/summary")) return json({...summaryBody(rows.length), generation});
        return Promise.resolve(new Response(`no route for ${path}`, {status: 404}));
    });
    resetJournalView();
    editing.clearNotice();
    await editing.probe();
    await serve([foods(2), rent(1)], "g1");
});
afterEach(() => {
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    vi.unstubAllGlobals();
    keymap.reset();
    quickEdit.reset();
});

const field = (): HTMLInputElement => {
    const input = document.querySelector<HTMLInputElement>("tbody input[type='text'], tbody input:not([type])");
    if (input === null) throw new Error("no inline field");
    return input;
};

describe("COMPONENT TransactionTable when the journal changes under an edit", () => {
    it("drops a description being typed once another transaction holds the row's index, and says so", async () => {
        render(TransactionTable);
        await press("j");
        await press("e");
        await fireEvent.input(field(), {target: {value: "Groceries"}});
        await serve([foods(3), rent(2), gas(1)], "g2");
        expect(document.querySelector("tbody input")).toBeNull();
        expect(writes).toEqual([]);
        expect(editing.notice?.message).toMatch(/journal changed/);
    });

    it("does the same for a category being typed", async () => {
        render(TransactionTable);
        await press("j");
        await press("c");
        await fireEvent.input(field(), {target: {value: "expenses:food"}});
        await serve([foods(3), rent(2), gas(1)], "g2");
        expect(document.querySelector("tbody input")).toBeNull();
        expect(writes).toEqual([]);
        expect(editing.notice?.message).toMatch(/journal changed/);
    });

    it("keeps the field through a refresh that left the transaction as it was", async () => {
        render(TransactionTable);
        await press("j");
        await press("e");
        await fireEvent.input(field(), {target: {value: "Groceries"}});
        await serve([foods(2), rent(1)], "g2");
        expect(field().value).toBe("Groceries");
        await fireEvent.keyDown(field(), {key: "Enter"});
        await vi.waitFor(() => expect(writes).toHaveLength(1));
        expect(writes[0]).toContain('POST /api/transactions/batch {"edits":[{"index":2,"fingerprint":"fp-2-0"');
        expect(editing.notice).toBeNull();
    });

    it("disarms a delete, so confirming it cannot take another transaction", async () => {
        render(TransactionTable);
        await press("j");
        await press("x");
        expect(screen.getByText("Keep")).toBeTruthy();
        await serve([foods(3), rent(2), gas(1)], "g2");
        expect(screen.queryByText("Keep")).toBeNull();
        expect(writes).toEqual([]);
        expect(editing.notice?.message).toMatch(/journal changed/);
    });
});
