// Feeding the windowed journal to a mounted component: domain
// transactions served through the fake engine's `/api/journal/rows` and
// `/api/journal/summary`, exactly as the engine would serve them, so a test
// drives the REAL journal view store rather than a mock of it.

import {vi} from "vitest";
import type {Dec} from "#lib/domain/money.js";
import type {Amount, Transaction} from "#lib/domain/types.js";
import type {Problem} from "#lib/checks/engine.js";
import type {RunningPinQuery} from "#lib/api/native.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {FAKE_ENGINE, routes} from "./fakeEngine";

const wireDec = (d: Dec): {m: string; p: number} => ({m: d.m.toString(), p: d.p});

/** A domain amount as the engine serves it inside a row. */
export function wireAmount(amount: Amount): Record<string, unknown> {
    const out: Record<string, unknown> = {commodity: amount.commodity, qty: wireDec(amount.qty), style: amount.style};
    if (amount.cost !== undefined) out.cost = {commodity: amount.cost.commodity, qty: wireDec(amount.cost.qty), per: amount.cost.per};
    if (amount.lot !== undefined) {
        const lot = amount.lot;
        out.lot = {
            ...(lot.date === undefined ? {} : {date: lot.date}),
            ...(lot.label === undefined ? {} : {label: lot.label}),
            ...(lot.cost === undefined ? {} : {cost: {commodity: lot.cost.commodity, qty: wireDec(lot.cost.qty), per: lot.cost.per}}),
        };
    }
    return out;
}

/** A domain transaction as `/api/journal/rows` serves it. */
export function wireRow(txn: Transaction, flags: Pick<Problem, "rule" | "severity" | "message">[] = []): Record<string, unknown> {
    return {
        index: txn.index,
        date: txn.date,
        ...(txn.date2 === undefined ? {} : {date2: txn.date2}),
        status: txn.status,
        code: txn.code,
        description: txn.description,
        comment: txn.comment,
        tags: txn.tags,
        ...(txn.csv === undefined ? {} : {csv: txn.csv}),
        postings: txn.postings.map((posting) => ({
            account: posting.account,
            amounts: posting.amounts.map(wireAmount),
            status: posting.status,
            comment: posting.comment,
            tags: posting.tags,
            ...(posting.date === undefined ? {} : {date: posting.date}),
            ...(posting.type === undefined ? {} : {type: posting.type}),
            ...(posting.balanceAssertion === undefined
                ? {}
                : {
                      balanceAssertion: {
                          amount: wireAmount(posting.balanceAssertion.amount),
                          inclusive: posting.balanceAssertion.inclusive,
                          total: posting.balanceAssertion.total,
                      },
                  }),
            ...(posting.generated === undefined ? {} : {generated: posting.generated}),
            ...(posting.elided === true ? {elided: true} : {}),
            ...(posting.lot === undefined
                ? {}
                : {
                      lot: {
                          role: posting.lot.role,
                          ...(posting.lot.generated === true ? {generated: true} : {}),
                          lots: posting.lot.lots.map((fragment) => ({
                              account: fragment.account,
                              ...(fragment.date === undefined ? {} : {date: fragment.date}),
                              ...(fragment.label === undefined ? {} : {label: fragment.label}),
                              amount: wireAmount(fragment.amount),
                              ...(fragment.basis === undefined ? {} : {basis: wireAmount(fragment.basis)}),
                          })),
                      },
                  }),
            ...(posting.written === undefined ? {} : {written: posting.written.map(wireAmount)}),
        })),
        flags,
    };
}

export const VIEW_GENERATION = "fake-1";

/** An empty-but-valid summary for `total` rows. */
export function summaryBody(total: number, overrides: Record<string, unknown> = {}): Record<string, unknown> {
    return {generation: VIEW_GENERATION, total, visibleNet: [], commodities: [], perCommodity: [], maxDepth: 1, primary: null, ...overrides};
}

/**
 * Stub `fetch` so the windowed routes serve `txns` (already in display order)
 * and point the journal view at them; resolves once the first block is in.
 * `extra` adds or overrides routes; `pinned` pins a running balance and gives
 * each row (same order as `txns`) its wire `running` cell. Pair with `afterEach(() => vi.unstubAllGlobals())`.
 */
export async function showRows(
    txns: readonly Transaction[],
    extra: Record<string, unknown> = {},
    pinned: {pin: RunningPinQuery; running: readonly Record<string, unknown>[]} | null = null
): Promise<void> {
    const plain = txns.map((txn) => wireRow(txn));
    // With a pin, each row carries its `running` cell — but only when the
    // request asked for one (`balance=`), exactly as the engine answers.
    const withRunning = pinned === null ? plain : plain.map((row, i) => ({...row, running: pinned.running[i]}));
    const table = routes({"/api/journal/summary": summaryBody(txns.length), ...extra});
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        const url = new URL(String(input));
        if (url.pathname.endsWith("/api/journal/rows")) {
            const offset = Number(url.searchParams.get("offset") ?? 0);
            const limit = Number(url.searchParams.get("limit") ?? 200);
            const rows = url.searchParams.get("balance") === null ? plain : withRunning;
            const ordered = url.searchParams.get("order") === "asc" ? [...rows].reverse() : rows;
            const body = {generation: VIEW_GENERATION, total: rows.length, offset, rows: ordered.slice(offset, offset + limit)};
            return Promise.resolve(new Response(JSON.stringify(body), {status: 200}));
        }
        return table(String(input));
    });
    resetJournalView();
    journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""}, pinned?.pin ?? null);
    await vi.waitFor(() => {
        if (journalView.total === null) throw new Error("rows not loaded yet");
    });
}
