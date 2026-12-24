// An entry made from CSV data the journal includes (`include bank.csv`) is
// read-only: the row carries a `csv` badge, no editor, no status button, no
// swipe, and the keys that edit a row open its details instead, which say
// which row and rules it came from. The ordinary row beside it still edits.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, Transaction} from "#lib/domain/types.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {filters} from "#lib/stores/filters.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {summaryBody, VIEW_GENERATION, wireRow} from "#lib/testing/journalViewFixture.js";
import {txnModal} from "./edit/modalState.svelte";
import {rowActions} from "./rowAction.svelte";
import TransactionTable from "./TransactionTable.svelte";

const USD: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style: USD});

const txn = (index: number, description: string, extra: Partial<Transaction> = {}): Transaction => ({
    index,
    date: "2026-04-10",
    status: "unmarked",
    description,
    code: "",
    comment: "",
    tags: [],
    postings: [
        {account: "expenses:transit", amounts: [usd(450)], status: "unmarked", comment: "", tags: []},
        {account: "assets:cash", amounts: [usd(-450)], status: "unmarked", comment: "", tags: []},
    ],
    ...extra,
});

const FROM_CSV = txn(2, "Tram", {csv: {file: "bank.csv", line: 3, rules: "bank.csv.rules"}});
const WRITTEN = txn(1, "Bagel");

let writes: string[] = [];

async function show(width: number): Promise<void> {
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => width});
    await connectFakeEngine();
    writes = [];
    const rows = [FROM_CSV, WRITTEN].map((t) => wireRow(t));
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input));
        const json = (body: unknown) => Promise.resolve(new Response(JSON.stringify(body), {status: 200}));
        if (/\/api\/transactions\/\d+$/.test(url.pathname)) writes.push(`${init?.method ?? "GET"} ${url.pathname}`);
        if (url.pathname.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (url.pathname.endsWith("/api/journal/rows")) return json({generation: VIEW_GENERATION, total: rows.length, offset: 0, rows});
        if (url.pathname.endsWith("/api/journal/summary")) return json(summaryBody(rows.length));
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    await editing.probe();
    resetJournalView();
    journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""});
    await vi.waitFor(() => {
        if (journalView.total === null) throw new Error("not loaded");
    });
    render(TransactionTable);
    await tick();
}

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

const rowOf = (index: number): HTMLElement => document.querySelector(`tbody tr[data-txn='${index}']`) as HTMLElement;

beforeEach(() => {
    filters.reset();
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {configurable: true, get: () => 600});
});

afterEach(() => {
    txnModal.close();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
    keymap.reset();
    rowActions.reset();
    resetJournalView();
});

describe("COMPONENT TransactionTable with an entry made from CSV data", () => {
    it("badges that row only, and the badge opens its details without an edit button", async () => {
        await show(1024);
        expect(screen.getAllByTestId("csv-badge")).toHaveLength(1);
        const badge = within(rowOf(FROM_CSV.index)).getByTestId("csv-badge");
        expect(badge.getAttribute("title")).toContain("line 3 of bank.csv");

        await fireEvent.click(badge);
        expect(screen.getByTestId("detail-csv").textContent).toContain("bank.csv.rules");
        expect(screen.queryByTestId("detail-actions")).toBeNull();
    });

    it("has no status button, while the ordinary row does", async () => {
        await show(1024);
        expect(rowOf(FROM_CSV.index).querySelector("[aria-label^='Cycle status']")).toBeNull();
        expect(rowOf(WRITTEN.index).querySelector("[aria-label^='Cycle status']")).not.toBeNull();
    });

    it.each(["Enter", "e", "c", "s", "x"])("`%s` opens its details and writes nothing", async (key) => {
        await show(1024);
        await press("j");
        await press(key);
        expect(screen.getByTestId("detail-csv")).toBeTruthy();
        expect(txnModal.open).toBe(false);
        expect(writes).toEqual([]);
    });

    it("leaves the ordinary row's editor alone", async () => {
        await show(1024);
        await press("j");
        await press("j");
        await press("Enter");
        expect(screen.queryByTestId("txn-detail")).toBeNull();
        expect(txnModal.open).toBe(true);
        expect(txnModal.targetIndex).toBe(WRITTEN.index);
    });

    it("on a phone, a tap opens the same details with nothing to edit", async () => {
        await show(390);
        const [card] = await screen.findAllByTestId("journal-card");
        await fireEvent.click(card);
        expect(screen.getByTestId("detail-csv")).toBeTruthy();
        expect(screen.queryByTestId("detail-edit")).toBeNull();
    });
});
