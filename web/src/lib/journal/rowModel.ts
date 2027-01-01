// Pure row-model helpers for the journal view: the source→destination
// arrow heuristic, display amounts, totals formatting, and the fixed-pitch
// windowing math for the virtualized table (the fixed-pitch case of
// lineGeometry.ts, which the table now uses directly). No runtime Svelte imports, so
// vitest runs these in node.
//
// Filtering and display ORDER are the engine's now
// (crates/ledgeline-core/src/view/filter.rs): the client holds only the rows
// near the viewport.

import {readComment} from "#lib/domain/comments.js";
import {add, formatAmount, isZero, neg, type Dec, type MixedAmount} from "#lib/domain/money.js";
import type {Amount, AmountStyle, ISODate, Posting, Transaction, TxnStatus} from "#lib/domain/types.js";
import type {JournalAmounts, JournalRows} from "#lib/settings/uiPrefs.js";
import type {ColumnConfig} from "#lib/stores/settings.svelte.js";
import {buildLineLayout, lineGeometry, type DisplaySlot, type LineGeometry, type RowsMode, type RowWindow} from "./lineGeometry";
import {shortDay} from "#lib/format/dates.js";

export type {DisplaySlot, RowWindow};

type Sign = -1 | 0 | 1;

/** Net sign of `amounts` across their commodities; null when commodities disagree in sign. */
function netSign(amounts: readonly Amount[]): Sign | null {
    const net: MixedAmount = new Map();
    for (const amount of amounts) {
        const prev = net.get(amount.commodity);
        net.set(amount.commodity, prev === undefined ? amount.qty : add(prev, amount.qty));
    }
    let sign: Sign = 0;
    for (const qty of net.values()) {
        if (isZero(qty)) continue;
        const s: Sign = qty.m < 0n ? -1 : 1;
        if (sign === 0) sign = s;
        else if (sign !== s) return null;
    }
    return sign;
}

/** Where an entry made from included CSV data comes from, and why it can't be edited; null for one a journal file holds. */
export function csvNote(txn: Transaction): string | null {
    const csv = txn.csv;
    if (csv === undefined) return null;
    return `From line ${csv.line} of ${csv.file}, by the rules in ${csv.rules}. It is read-only here: change either file to change it.`;
}

export type AccountFlow =
    | {kind: "flow"; source: string; dest: string}
    | {kind: "list"; accounts: string[]}
    /**
     * A row of one account's register: the entry's other accounts, and which
     * way the money went between them and that account.
     */
    | {kind: "others"; accounts: string[]; way: Way};

/** `to` the other accounts, or `from` them. */
type Way = "to" | "from";

/** What is drawn for each way: before the names, so that they all start in one place. */
export const WAY_ARROW: Readonly<Record<Way, string>> = {to: "→", from: "←"};

const isIn = (root: string, account: string): boolean => account === root || account.startsWith(`${root}:`);

/** What an entry posts to an account and everything below it, generated or not: a fee or a tax is money too. */
const ownPostings = (txn: Transaction, account: string): Posting[] => txn.postings.filter((posting) => isIn(account, posting.account));

/**
 * The other accounts the file writes in an entry of `registerOf`'s register.
 * Null when it has none there, or nothing else, or nothing says which way the
 * money went: two commodities crossed, or it came out even.
 */
function othersOf(txn: Transaction, registerOf: string): AccountFlow | null {
    const others = writtenPostings(txn).filter((posting) => !isIn(registerOf, posting.account));
    const sign = netSign(ownPostings(txn, registerOf).flatMap((posting) => posting.amounts));
    if (others.length === 0 || sign === null || sign === 0) return null;
    return {kind: "others", accounts: [...new Set(others.map((posting) => posting.account))], way: sign === -1 ? "to" : "from"};
}

/**
 * Whether the file does NOT write this posting: an `=` rule generated it
 * (`hledger --auto`), or hledger 2's lot tracking did (an inferred
 * gain leg, a transfer fee's split). Neither is ever edited.
 */
export function isGeneratedPosting(posting: Posting): boolean {
    return posting.generated !== undefined || posting.lot?.generated === true;
}

/**
 * The postings the journal file WRITES — everything but what an `=` rule or
 * lot tracking generated ({@link isGeneratedPosting}). The source→destination
 * chips and the displayed amount read only these, so a two-leg sale with a
 * sales-tax rule still reads `revenue:sales → assets:checking`, not a
 * four-way split, and a stock sale's inferred gain leg is no third account.
 */
export function writtenPostings(txn: Transaction): Posting[] {
    return txn.postings.filter((posting) => !isGeneratedPosting(posting));
}

/** The postings lot tracking generated (inferred gains, a transfer fee's split), in the order they are served. */
export function lotGeneratedPostings(txn: Transaction): Posting[] {
    return txn.postings.filter((posting) => posting.lot?.generated === true);
}

/** The postings `=` rules generated, in the order they are served. */
export function generatedPostings(txn: Transaction): Posting[] {
    return txn.postings.filter((posting) => posting.generated !== undefined);
}

/** The distinct rules behind a transaction's generated postings, first-seen order. */
export function generatingRules(txn: Transaction): {rule: number; query: string}[] {
    const seen = new Map<number, string>();
    for (const posting of txn.postings) {
        if (posting.generated !== undefined && !seen.has(posting.generated.rule)) seen.set(posting.generated.rule, posting.generated.query);
    }
    return [...seen.entries()].map(([rule, query]) => ({rule, query}));
}

/**
 * From→to arrow heuristic: postings with net-negative MixedAmount are sources,
 * net-positive are destinations. Renders as `source → dest` only for the simple
 * case of exactly one source and one destination account; N-way splits (>2
 * distinct sides) and sign-mixed postings degrade to a plain account list.
 *
 * In the register of one account (`registerOf`), only the others: that one is
 * on every row. Where that can't be done ({@link othersOf}), as anywhere else.
 */
export function accountFlow(txn: Transaction, registerOf: string | null = null): AccountFlow {
    const others = registerOf === null ? null : othersOf(txn, registerOf);
    if (others !== null) return others;
    const sources: string[] = [];
    const dests: string[] = [];
    let degrade = false;
    const written = writtenPostings(txn);
    for (const posting of written) {
        const sign = netSign(posting.amounts);
        if (sign === null) {
            degrade = true;
            break;
        }
        if (sign === -1 && !sources.includes(posting.account)) sources.push(posting.account);
        else if (sign === 1 && !dests.includes(posting.account)) dests.push(posting.account);
    }
    if (!degrade && sources.length === 1 && dests.length === 1 && sources[0] !== dests[0]) {
        return {kind: "flow", source: sources[0], dest: dests[0]};
    }
    const accounts: string[] = [];
    for (const posting of written) {
        if (!accounts.includes(posting.account)) accounts.push(posting.account);
    }
    return {kind: "list", accounts};
}

/** {@link accountFlow} of a linked transfer, from its two real accounts, source first. */
export function transferFlow([source, dest]: readonly [string, string], registerOf: string | null = null): AccountFlow {
    if (registerOf !== null && isIn(registerOf, source) !== isIn(registerOf, dest))
        return isIn(registerOf, source) ? {kind: "others", accounts: [dest], way: "to"} : {kind: "others", accounts: [source], way: "from"};
    return {kind: "flow", source, dest};
}

/** A flow as one line of text: a card's. */
export function accountsText(flow: AccountFlow): string {
    if (flow.kind === "flow") return `${flow.source} → ${flow.dest}`;
    const names = flow.accounts.join(" · ");
    return flow.kind === "others" ? `${WAY_ARROW[flow.way]} ${names}` : names;
}

/**
 * The account a row's category field changes when none was pointed at: where
 * the money went, or the first account of an N-way split. Always one the row
 * shows.
 */
export function categoryOf(txn: Transaction, registerOf: string | null = null): string | null {
    const flow = accountFlow(txn, registerOf);
    return flow.kind === "flow" ? flow.dest : (flow.accounts[0] ?? null);
}

function sumWhere(postings: readonly Posting[], pick: (qty: Dec) => boolean, negate: boolean): Amount[] {
    const sums = new Map<string, {qty: Dec; style: AmountStyle}>();
    for (const posting of postings) {
        for (const amount of posting.amounts) {
            if (!pick(amount.qty)) continue;
            const qty = negate ? neg(amount.qty) : amount.qty;
            const prev = sums.get(amount.commodity);
            sums.set(amount.commodity, prev === undefined ? {qty, style: amount.style} : {qty: add(prev.qty, qty), style: prev.style});
        }
    }
    return [...sums.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([commodity, {qty, style}]) => ({commodity, qty, style}));
}

/**
 * The transaction's displayed magnitude: per-commodity sum of the positive
 * (destination-side) amounts, styled from the txn's own amounts. Falls back to
 * |negatives| when no entry is positive; empty for zero-amount transactions.
 * Generated postings are left out: a 10% tax rule must not make a $100 sale
 * read $110.
 *
 * Where the row leaves out the account of a register ({@link accountFlow}), what
 * went in or out of that: of a $5,000 salary with $1,000 of tax, the $4,000
 * that came in.
 */
export function txnFlowAmounts(txn: Transaction, registerOf: string | null = null): Amount[] {
    const flow = accountFlow(txn, registerOf);
    if (registerOf !== null && flow.kind === "others")
        return sumWhere(ownPostings(txn, registerOf), () => true, flow.way === "to").filter((amount) => !isZero(amount.qty));
    const written = writtenPostings(txn);
    const positive = sumWhere(written, (qty) => qty.m > 0n, false);
    return positive.length > 0 ? positive : sumWhere(written, (qty) => qty.m < 0n, true);
}

/** Comment texts for the indicator tooltip, as they are read: txn comment first, then posting comments prefixed with their account. */
export function txnComments(txn: Transaction): string[] {
    const out: string[] = [];
    const own = readComment(txn.comment);
    if (own !== "") out.push(own);
    for (const posting of txn.postings) {
        const comment = readComment(posting.comment);
        if (comment !== "") out.push(`${posting.account}: ${comment}`);
    }
    return out;
}

export interface TotalLine {
    text: string;
    negative: boolean;
}

/** Format a MixedAmount for the totals footer, one line per commodity, sorted by commodity. */
export function formatTotals(totals: MixedAmount, styles: ReadonlyMap<string, AmountStyle>): TotalLine[] {
    return [...totals.entries()]
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([commodity, qty]) => {
            const style = styles.get(commodity) ?? {side: "R" as const, spaced: true, precision: qty.p, decimalPoint: ".", digitGroups: null};
            return {text: formatAmount({commodity, qty, style}), negative: qty.m < 0n};
        });
}

/**
 * A journal card's date: "Jun 20" in the current year, "Jun 20, 2025"
 * in any other, so a year never goes missing in an all-dates list. The table
 * keeps the ISO date.
 */
export function cardDate(date: ISODate, today: ISODate): string {
    return shortDay(date, today);
}

/**
 * The totals footer's noun: "row" when the view folds something into one row
 * — a linked transfer pair or a month of recognition entries
 * — so `total` counts rows; "transaction" otherwise. Recognition
 * is never grouped while a running balance is pinned, so the pin turns that
 * half off.
 */
export function footerNoun(summary: {transfers: number; recognitionGrouped: number} | null, pinned: boolean): "row" | "transaction" {
    if (summary === null) return "transaction";
    return summary.transfers > 0 || (!pinned && summary.recognitionGrouped > 0) ? "row" : "transaction";
}

export function periodLabel(from: ISODate | null, to: ISODate | null): string {
    if (from === null && to === null) return "all dates";
    if (from === null) return `through ${to}`;
    if (to === null) return `from ${from}`;
    return `${from} – ${to}`;
}

/**
 * The table's row geometry, in rem because the classes that draw it are: an
 * `h-10` table row, an `h-7` posting line, an `h-20`
 * (three-line) card plus its `mb-2`, the card wrapper's `p-2`, and the
 * container width below which the table becomes cards. That is the
 * `md` breakpoint (48rem on <body>) less <main>'s 2rem of padding:
 * the list's own width is what is measured. In rem, because what has to fit
 * is rem-sized columns.
 */
export const LIST_GEOMETRY_REM = {rowPitch: 2.5, linePitch: 1.75, cardPitch: 5.5, cardHeight: 5, cardInset: 0.5, cardBreakpoint: 46} as const;

export interface ListGeometry {
    mode: "card" | "table";
    /** px from one row's top to the next. */
    pitch: number;
    /** px of the row itself (a card's pitch less its margin). */
    rowHeight: number;
    /** px of padding above the first row (the card wrapper's). */
    topInset: number;
}

/**
 * The virtualized list's geometry in px for a container `containerWidth` px
 * wide at a root of `root` px per rem. At the 200 % interface scale an `h-10`
 * row is 80px, and a pitch left at 40 would window the wrong rows and anchor
 * the cursor half a screen off — so this is the one place the pitch comes from.
 */
export function listGeometry(containerWidth: number, root: number): ListGeometry {
    const g = LIST_GEOMETRY_REM;
    if (containerWidth < g.cardBreakpoint * root)
        return {mode: "card", pitch: g.cardPitch * root, rowHeight: g.cardHeight * root, topInset: g.cardInset * root};
    return {mode: "table", pitch: g.rowPitch * root, rowHeight: g.rowPitch * root, topInset: 0};
}

/**
 * Fixed-pitch windowing over a scroll container. Rows are laid out on a
 * `rowPitch`-px grid; only the slice covering the viewport (± `overscan` rows)
 * is rendered, so the rendered-row count is bounded by
 * `ceil(viewportHeight / rowPitch) + 1 + 2 * overscan` — independent of `total`.
 * Invariant: `padTop + (end - start) * rowPitch + padBottom === total * rowPitch`.
 */
export function computeWindow(scrollTop: number, viewportHeight: number, rowPitch: number, total: number, overscan = 10): RowWindow {
    if (rowPitch <= 0) throw new RangeError(`computeWindow: rowPitch must be positive, got ${rowPitch}`);
    return fixedPitch(total, rowPitch).window(scrollTop, viewportHeight, overscan);
}

/** `total` rows of one pitch: no posting lines, no extra slots, no per-row arrays. */
function fixedPitch(total: number, pitch: number, rowHeight = pitch): LineGeometry {
    return lineGeometry(buildLineLayout({total}), {header: pitch, line: 0, rowHeight});
}

/**
 * Scroll offset that CENTRES row `position`.
 *
 * This is the problems-drawer behaviour: a jump from somewhere else wants
 * context around its target. Arithmetic rather than `scrollIntoView`, because
 * the target row is usually not mounted — that is the whole point of the
 * windowing above, and it is why there is no `scrollIntoView` call anywhere in
 * this component.
 */
export function centerOffset(position: number, pitch: number, viewportHeight: number, topInset = 0): number {
    return fixedPitch(0, pitch).centerOffset(position, viewportHeight, topInset);
}

/**
 * Smallest offset that brings row `position` fully into view, or `scrollTop`
 * unchanged when it already is.
 *
 * This is the CURSOR behaviour, and it is deliberately different from
 * `centerOffset`: `j` and `k` must not throw the whole page around on every
 * keystroke.
 *
 * `headroom` is the sticky `<thead>`'s height. The header is sticky INSIDE the
 * scroll box, so it paints over the first `headroom` px of a viewport that
 * `clientHeight` counts in full — without it the row `j` just landed on sits
 * underneath the header. `rowHeight` is the row's own height, which in card mode
 * is smaller than `pitch` (a 96px card in a 104px slot).
 */
export function nearestOffset(
    scrollTop: number,
    position: number,
    pitch: number,
    rowHeight: number,
    viewportHeight: number,
    total: number,
    headroom = 0,
    topInset = 0
): number {
    // `headroom` counts TWICE, and missing the first use was a real bug.
    //
    // A sticky <thead> is pinned when you scroll, but it still occupies its
    // normal flow space — so row 0 begins at `headroom` px into the scrollable
    // content, not at 0. Ignoring that under-scrolled every downward move by
    // exactly the header's height, which left the LAST row sitting just below
    // the fold: invisible in jsdom (no layout) and caught only by Playwright's
    // `toBeInViewport`. lineGeometry.ts keeps the arithmetic.
    return fixedPitch(total, pitch, rowHeight).nearestOffset(scrollTop, position, viewportHeight, headroom, topInset);
}

// ---------------------------------------------------------------------------
// Expanded transfer rows
//
// A collapsed transfer row expands IN PLACE into its two halves, each an
// ordinary row of the same pitch: two more slots per expanded row, given to
// lineGeometry.ts as an override (`transferOverrides`). The engine's row
// positions are untouched; these map a DISPLAY slot to the engine row it
// shows (and which half, for the two slots under an expanded row) and back.
// ---------------------------------------------------------------------------

/** How many halves an expanded transfer row shows under itself. */
export const TRANSFER_HALVES = 2;

/** An expanded transfer's override: two extra one-line slots. */
export const TRANSFER_HALF_SLOTS: {readonly extraSlots: readonly number[]} = Object.freeze({
    extraSlots: Object.freeze(new Array<number>(TRANSFER_HALVES).fill(0)),
});

/** The lineGeometry overrides for the expanded transfer rows at `expanded` (engine positions). */
export function transferOverrides(expanded: readonly number[]): Map<number, {readonly extraSlots: readonly number[]}> {
    return new Map(expanded.map((position) => [position, TRANSFER_HALF_SLOTS]));
}

/** Ascending, distinct, and inside `total`: the only `expanded` lists the mappings below are defined over. */
export function expandedWithin(expanded: readonly number[], total: number): number[] {
    return [...new Set(expanded)].filter((position) => position >= 0 && position < total).sort((a, b) => a - b);
}

/** The table's slot count: every engine row, plus two for each expanded one. */
export function displayTotal(total: number, expanded: readonly number[]): number {
    return buildLineLayout({total, overrides: transferOverrides(expanded)}).slots;
}

/** The engine row (and half) at display slot `slot`. `expanded` must be `expandedWithin` the total. */
export function slotAt(slot: number, expanded: readonly number[]): DisplaySlot {
    // Rows at or below `slot` are all that can shift it.
    return buildLineLayout({total: slot + 1, overrides: transferOverrides(expanded)}).positionAt(slot);
}

/** The display slot of engine row `position` itself. */
export function slotOf(position: number, expanded: readonly number[]): number {
    return buildLineLayout({total: position + 1, overrides: transferOverrides(expanded)}).slotOf(position);
}

/** Rows in a Ctrl-d / Ctrl-u step. Always at least 1, so the key is never a silent no-op. */
export function halfPageRows(viewportHeight: number, pitch: number): number {
    if (pitch <= 0) return 1;
    return fixedPitch(0, pitch).halfPageSlots(0, 1, viewportHeight);
}

// ---------------------------------------------------------------------------
// Rows modes
// ---------------------------------------------------------------------------

/** The journal settings that decide the rows mode. */
export interface RowsPrefs {
    journalRows: JournalRows;
    journalDetail: boolean;
    journalAmounts: JournalAmounts;
}

/**
 * The rows mode the settings ask for: Debit and Credit and the `d`
 * toggle show every posting; otherwise the Rows setting decides.
 */
export function requestedRowsMode(prefs: RowsPrefs): RowsMode {
    return prefs.journalAmounts === "debitCredit" || prefs.journalDetail ? "detail" : prefs.journalRows;
}

/** Posting lines need the Accounts and Amount columns, so auto and detail keep them on whatever the View menu says. */
export function effectiveColumns(columns: ColumnConfig, mode: RowsMode): ColumnConfig {
    return mode === "compact" || (columns.accounts && columns.amount) ? columns : {...columns, accounts: true, amount: true};
}

/** The next status in the inline cycle: unmarked → pending → cleared → unmarked. */
export function nextStatus(status: TxnStatus): TxnStatus {
    return status === "unmarked" ? "pending" : status === "pending" ? "cleared" : "unmarked";
}

/**
 * The month a posted recognition entry is grouped under (its
 * date's), or null when `txn` is not one — a transaction tagged with both
 * `recognition` and `recognized`, as `accrual::is_posted_entry` reads it.
 * The table indents an expanded month's members by it.
 */
export function recognitionMonth(txn: Transaction): string | null {
    const names = new Set(txn.tags.map(([name]) => name));
    return names.has("recognition") && names.has("recognized") ? txn.date.slice(0, 7) : null;
}

/** The entry Reconcile writes to close a statement: it asserts a balance and moves no money. */
export function isStatementEntry(txn: Transaction): boolean {
    const names = txn.tags.map(([name]) => name);
    return names.includes("statement") && names.includes("reconciled");
}
