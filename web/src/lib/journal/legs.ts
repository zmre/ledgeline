// Posting lines for one transaction (plan 52 D3–D6, D16): what an expanded
// journal row draws under its header line. Pure, no Svelte, so vitest runs it
// in node and the renderer (PostingLine.svelte) only lays the cells out.
//
// - The header carries the code, `=date2` and the transaction's tags (D2).
// - Each line carries one posting's own status and date, its note (D3), its
//   account and virtual kind (D4), and its amounts (D5/D6).
// - Signed amounts are the posting's amounts as written, one row each.
//   Debit/Credit carries a priced amount at its cost through `rowValue`, the
//   same rule as the xlsx export, with the as-written quantity in the note.
// - Grouped (D16, the `L` key) is one line per distinct account in first-seen
//   order, with the net per commodity (signed) or gross debits and credits.
//
// The engine counts a line as max(1, amounts) rows (D9); `legRowCount` is the
// same count over these lines so a renderer can clip to the engine's number.
//
// Account abbreviation (D4) is not done here: it depends on the measured
// column width. `uniformAccountDepth` in lib/domain/accounts.ts picks the one
// depth for a transaction's `lines.map((line) => line.account)`.

import {commentFreeText, commentTagNames, isCardTag} from "#lib/api/editMapping.js";
import {add, formatAmount, neg, type Dec} from "#lib/domain/money.js";
import type {Amount, AmountLot, AmountStyle, BalanceAssertion, GeneratedBy, ISODate, Posting, PostingType, Transaction, TxnStatus} from "#lib/domain/types.js";
import {DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
import {rowValue} from "#lib/format/rowValue.js";
import type {JournalAmounts} from "#lib/settings/uiPrefs.js";

/** A commodity's display style, as the journal's style map gives it (`styleOf` in lib/format/amounts.ts). */
export type StyleOf = (commodity: string) => AmountStyle;

export interface LegOptions {
    /** Signed amounts, or Debit and Credit (plan 52 D6). */
    amounts: JournalAmounts;
    /** One line per distinct account (D16). Ignored, in effect, when no account repeats. */
    grouped?: boolean;
    /**
     * Styles for a cost's commodity, which carries none of its own. Defaults
     * to the styles the transaction's own amounts use, then the app's fallback.
     */
    styleOf?: StyleOf;
}

/** The header line's facts (D2): drawn muted in the Accounts cell. */
export interface LegHeader {
    /** The transaction code, `""` when it has none. Drawn before the description as `(1042)`. */
    code: string;
    date2: ISODate | null;
    /** The transaction's written tags as `name:value`, space-separated; `""` when none. */
    tagsText: string;
    /** `=date2` then the tags, two spaces apart: the cell's text and its full tooltip. */
    factsText: string;
}

/** One amount as a cell draws it. */
export interface AmountCell {
    /**
     * Signed: the posting's amount as written. Debit/Credit: its value
     * (at cost when priced), unsigned, so `formatAmount` gives the cell text.
     */
    amount: Amount;
    text: string;
    /** Only ever true for a signed amount; a posting line does not colour it (D5). */
    negative: boolean;
    /** Not written in the file: the balancer inferred it (plan 32 D35). Drawn italic. */
    elided: boolean;
    /** An unbalanced `(virtual)` amount in a Debit/Credit column: outside the balance, drawn muted (D6). */
    muted: boolean;
}

/** One visual row of a posting line's amounts. */
export type AmountRow = {kind: "signed"; cell: AmountCell} | {kind: "debitCredit"; debit: AmountCell | null; credit: AmountCell | null};

export interface PostingLine {
    /** The postings this line stands for, as indexes into `txn.postings`: one, or a group's members. */
    postingIndexes: readonly number[];
    /** The posting's OWN status mark, null when it has none (D1). */
    status: Exclude<TxnStatus, "unmarked"> | null;
    /** The posting's OWN date (a `date:` tag), null when it has none (D1). */
    date: ISODate | null;
    /** The Description cell (D3), one line; `""` when the posting has nothing to say. */
    note: string;
    /** Everything the note abbreviates, one part per line: the cell's tooltip. */
    noteTitle: string;
    /** The full account name, without brackets. */
    account: string;
    /** `(a)` or `[a]`: the renderer draws the brackets, muted (D4). */
    virtual: PostingType;
    /** The `=` rule that generated it, null for a written posting. Drawn italic with the `auto` badge. */
    generated: GeneratedBy | null;
    /**
     * hledger 2's lot tracking generated it (plan 55): an inferred realised
     * gain, or a transfer fee's split. Not in the file, never edited; drawn
     * italic, like an inferred amount, with an `inferred` badge.
     */
    lotGenerated: boolean;
    /** Some amount on the line was inferred (for a group: any member's). */
    elided: boolean;
    /** One entry per amount row; empty for a posting with no amount (it still takes one line). */
    amounts: readonly AmountRow[];
}

export interface TransactionLegs {
    header: LegHeader;
    lines: readonly PostingLine[];
}

/** Separates a note's parts on one line. */
const NOTE_SEPARATOR = " · ";

/**
 * Posting tags a note leaves out: what `isCardTag` leaves out, `--auto`'s
 * `generated-posting` (the `auto` badge says it), and `date` (the Date cell
 * shows it, D1).
 */
const UNSHOWN_POSTING_TAGS: ReadonlySet<string> = new Set(["generated-posting", "date"]);

function tagsText(tags: readonly (readonly [string, string])[], shown: (name: string) => boolean): string {
    return tags
        .filter(([name]) => shown(name))
        .map(([name, value]) => `${name}:${value}`)
        .join(" ");
}

/** `= $1,000.00`, `==* $5.00`: the assertion as hledger writes it. */
function assertionText(assertion: BalanceAssertion): string {
    return `${assertion.total ? "==" : "="}${assertion.inclusive ? "*" : ""} ${formatAmount(assertion.amount)}`;
}

/**
 * A priced amount's note part (D3). Signed shows the price and what it comes
 * to (`@ $265.40 = $-2,123.20`; a `@@` total is its own value). Debit/Credit
 * carries the value in its column, so the note keeps the as-written quantity
 * (`-8 VTI @ $265.40`), as the export's Quantity column does.
 */
function costText(amount: Amount, style: JournalAmounts, styleOf: StyleOf): string | null {
    const cost = amount.cost;
    if (cost === undefined) return null;
    const value = rowValue(amount, styleOf);
    if (style === "debitCredit") return value.quantity ?? null;
    const price = formatAmount({commodity: cost.commodity, qty: cost.qty, style: styleOf(cost.commodity)});
    if (!cost.per) return `@@ ${price}`;
    return `@ ${price} = ${formatAmount({commodity: value.commodity, qty: value.qty, style: styleOf(value.commodity)})}`;
}

interface Note {
    note: string;
    title: string;
}

/** A lot annotation as hledger writes it: `{2026-01-15, "L1", $50}`, `{{$500}}`, `{}`. */
export function lotText(lot: AmountLot, styleOf: StyleOf): string {
    const cost = lot.cost === undefined ? null : formatAmount({commodity: lot.cost.commodity, qty: lot.cost.qty, style: styleOf(lot.cost.commodity)});
    const body = [lot.date ?? null, lot.label === undefined ? null : `"${lot.label}"`, cost].filter((part) => part !== null).join(", ");
    return lot.cost?.per === false ? `{{${body}}}` : `{${body}}`;
}

/**
 * The lot part of a posting's note (plan 55 WP6): what lot tracking made of
 * it. A generated leg says what it is; a posting that moved several lots
 * names each (`2 lots: {2026-01-15, $50} 10, {2026-02-01, $60} 5`); one lot
 * is its annotation.
 */
export function lotNote(posting: Posting, styleOf: StyleOf): string {
    const lot = posting.lot;
    if (lot?.generated === true) return lot.role === "gain" ? "realised gain, inferred by lot tracking" : "transfer fee, split off by lot tracking";
    if (lot !== undefined && lot.lots.length > 1) {
        const parts = lot.lots.map((fragment) => {
            const basis = fragment.basis === undefined ? undefined : {commodity: fragment.basis.commodity, qty: fragment.basis.qty, per: true};
            const name = lotText({date: fragment.date, label: fragment.label, cost: basis}, styleOf);
            return `${name} ${formatAmount(fragment.amount)}`;
        });
        return `${lot.lots.length} lots: ${parts.join(", ")}`;
    }
    const annotated = posting.amounts.find((amount) => amount.lot !== undefined)?.lot;
    return annotated === undefined ? "" : lotText(annotated, styleOf);
}

/** D3's order: assertion, lot, cost conversion, the comment's free text, then the posting's tags. */
function postingNote(posting: Posting, style: JournalAmounts, styleOf: StyleOf): Note {
    const free = commentFreeText(posting.comment);
    // Only tags written on the posting itself: `posting.tags` also carries the
    // ones inherited from the transaction and the account (`type:X`).
    const written = commentTagNames(posting.comment);
    const tags = tagsText(posting.tags, (name) => written.has(name) && isCardTag(name) && !UNSHOWN_POSTING_TAGS.has(name));
    const parts = [
        posting.balanceAssertion === undefined ? "" : assertionText(posting.balanceAssertion),
        lotNote(posting, styleOf),
        ...posting.amounts.map((amount) => costText(amount, style, styleOf) ?? ""),
        free,
        tags,
    ].filter((part) => part !== "");
    return {note: parts.map((part) => part.replaceAll("\n", NOTE_SEPARATOR)).join(NOTE_SEPARATOR), title: parts.join("\n")};
}

function cell(amount: Amount, negative: boolean, elided: boolean, muted: boolean): AmountCell {
    return {amount, text: formatAmount(amount), negative, elided, muted};
}

/** A value as an unsigned Debit/Credit amount: the cost's style when priced, the amount's own otherwise. */
function unsigned(commodity: string, qty: Dec, style: AmountStyle): Amount {
    return {commodity, qty: qty.m < 0n ? neg(qty) : qty, style};
}

/** Drawn as inferred: the balancer's amount (D35), or a posting lot tracking generated. */
function inferred(posting: Posting): boolean {
    return posting.elided === true || posting.lot?.generated === true;
}

function signedRows(posting: Posting): AmountRow[] {
    const elided = inferred(posting);
    return posting.amounts.map((amount) => ({kind: "signed", cell: cell(amount, amount.qty.m < 0n, elided, false)}));
}

/** D6: positive is Debit, negative is Credit shown unsigned; a priced amount at its cost. */
function debitCreditRows(posting: Posting, styleOf: StyleOf): AmountRow[] {
    const elided = inferred(posting);
    const muted = posting.type === "virtual";
    return posting.amounts.map((amount) => {
        const value = rowValue(amount, styleOf);
        const shown = cell(unsigned(value.commodity, value.qty, valueStyle(amount, styleOf)), false, elided, muted);
        return value.qty.m < 0n ? {kind: "debitCredit", debit: null, credit: shown} : {kind: "debitCredit", debit: shown, credit: null};
    });
}

function valueStyle(amount: Amount, styleOf: StyleOf): AmountStyle {
    return amount.cost === undefined ? amount.style : styleOf(amount.cost.commodity);
}

function ownStatus(status: TxnStatus): Exclude<TxnStatus, "unmarked"> | null {
    return status === "unmarked" ? null : status;
}

function postingLine(posting: Posting, index: number, style: JournalAmounts, styleOf: StyleOf): PostingLine {
    const {note, title} = postingNote(posting, style, styleOf);
    return {
        postingIndexes: [index],
        status: ownStatus(posting.status),
        date: posting.date ?? null,
        note,
        noteTitle: title,
        account: posting.account,
        virtual: posting.type ?? "regular",
        generated: posting.generated ?? null,
        lotGenerated: posting.lot?.generated === true,
        elided: inferred(posting),
        amounts: style === "debitCredit" ? debitCreditRows(posting, styleOf) : signedRows(posting),
    };
}

/**
 * What makes two postings "the same account" for grouping: the name, its
 * virtual kind (`(a)` is not `a`), and the rule that generated it, so a
 * group's line still says truthfully whether it is written or `auto`.
 */
function groupKey(posting: Posting): string {
    return `${posting.type ?? "regular"}\u0000${posting.account}\u0000${posting.generated?.rule ?? ""}\u0000${posting.lot?.generated === true ? "lot" : ""}`;
}

/** Postings grouped by `groupKey`, groups in first-seen order, members in posting order. */
function groupsOf(txn: Transaction): number[][] {
    const groups = new Map<string, number[]>();
    txn.postings.forEach((posting, index) => {
        const key = groupKey(posting);
        const members = groups.get(key);
        if (members === undefined) groups.set(key, [index]);
        else members.push(index);
    });
    return [...groups.values()];
}

/** True when some account appears on more than one posting: the only time `L` is offered (D16). */
export function canGroup(txn: Transaction): boolean {
    return groupsOf(txn).some((members) => members.length > 1);
}

/** The one value every member shares, or null when they differ. */
function common<T>(values: readonly T[]): T | null {
    return values.every((value) => value === values[0]) ? (values[0] ?? null) : null;
}

interface Sum {
    qty: Dec;
    style: AmountStyle;
}

function addTo(sums: Map<string, Sum>, commodity: string, qty: Dec, style: AmountStyle): void {
    const prev = sums.get(commodity);
    sums.set(commodity, prev === undefined ? {qty, style} : {qty: add(prev.qty, qty), style: prev.style});
}

/** Signed: the net per commodity, first-seen order. */
function netRows(members: readonly Posting[], elided: boolean): AmountRow[] {
    const sums = new Map<string, Sum>();
    for (const posting of members) for (const amount of posting.amounts) addTo(sums, amount.commodity, amount.qty, amount.style);
    return [...sums.entries()].map(([commodity, {qty, style}]) => ({kind: "signed", cell: cell({commodity, qty, style}, qty.m < 0n, elided, false)}));
}

/** Debit/Credit: gross debits and gross credits per (value) commodity, side by side on one row. */
function grossRows(members: readonly Posting[], elided: boolean, styleOf: StyleOf): AmountRow[] {
    const debits = new Map<string, Sum>();
    const credits = new Map<string, Sum>();
    const order: string[] = [];
    for (const posting of members) {
        for (const amount of posting.amounts) {
            const value = rowValue(amount, styleOf);
            if (!order.includes(value.commodity)) order.push(value.commodity);
            const side = value.qty.m < 0n ? credits : debits;
            addTo(side, value.commodity, value.qty.m < 0n ? neg(value.qty) : value.qty, valueStyle(amount, styleOf));
        }
    }
    const muted = members.every((posting) => posting.type === "virtual");
    const sideCell = (sum: Sum | undefined, commodity: string): AmountCell | null =>
        sum === undefined ? null : cell({commodity, qty: sum.qty, style: sum.style}, false, elided, muted);
    return order.map((commodity) => ({
        kind: "debitCredit",
        debit: sideCell(debits.get(commodity), commodity),
        credit: sideCell(credits.get(commodity), commodity),
    }));
}

function groupLine(txn: Transaction, indexes: readonly number[], style: JournalAmounts, styleOf: StyleOf): PostingLine {
    if (indexes.length === 1) return postingLine(txn.postings[indexes[0]], indexes[0], style, styleOf);
    const members = indexes.map((index) => txn.postings[index]);
    const first = members[0];
    const elided = members.some(inferred);
    const count = `${members.length} postings`;
    const notes = members.map((posting) => postingNote(posting, style, styleOf).note).filter((note) => note !== "");
    return {
        postingIndexes: indexes,
        status: common(members.map((posting) => ownStatus(posting.status))),
        date: common(members.map((posting) => posting.date ?? null)),
        note: count,
        noteTitle: [count, ...notes].join("\n"),
        account: first.account,
        virtual: first.type ?? "regular",
        generated: first.generated ?? null,
        lotGenerated: first.lot?.generated === true,
        elided,
        amounts: style === "debitCredit" ? grossRows(members, elided, styleOf) : netRows(members, elided),
    };
}

/** The styles the transaction's own amounts use, then the app's fallback. */
function ownStyles(txn: Transaction): StyleOf {
    const styles = new Map<string, AmountStyle>();
    for (const posting of txn.postings) {
        for (const amount of posting.amounts) if (!styles.has(amount.commodity)) styles.set(amount.commodity, amount.style);
    }
    return (commodity) => styles.get(commodity) ?? DEFAULT_AMOUNT_STYLE;
}

/** The header line's facts (D2): code, `=date2`, and the written transaction tags. */
export function legHeader(txn: Transaction): LegHeader {
    const date2 = txn.date2 ?? null;
    const tags = tagsText(txn.tags, isCardTag);
    return {
        code: txn.code,
        date2,
        tagsText: tags,
        factsText: [date2 === null ? "" : `=${date2}`, tags].filter((part) => part !== "").join("  "),
    };
}

/** One transaction's header facts and posting lines, in the given amounts style, grouped or not. */
export function transactionLegs(txn: Transaction, options: LegOptions): TransactionLegs {
    const styleOf = options.styleOf ?? ownStyles(txn);
    const lines =
        options.grouped === true
            ? groupsOf(txn).map((indexes) => groupLine(txn, indexes, options.amounts, styleOf))
            : txn.postings.map((posting, index) => postingLine(posting, index, options.amounts, styleOf));
    return {header: legHeader(txn), lines};
}

/** Visual rows the lines take: each line max(1, its amount rows), the engine's count (D9) for ungrouped lines. */
export function legRowCount(lines: readonly PostingLine[]): number {
    return lines.reduce((total, line) => total + Math.max(1, line.amounts.length), 0);
}

/** One drawn posting-line row: a posting line's first amount row (or its only row), or a further amount of the same line (D5). */
export interface LegRow {
    line: PostingLine;
    /** This row's amounts, or null for a posting with none. */
    amount: AmountRow | null;
    /** The line's first row: it carries the status, date, note and account; the rest carry only an amount. */
    first: boolean;
}

/** What a band draws under its header when the engine gave it `budget` rows (D9). */
export interface ClippedLegRows {
    rows: LegRow[];
    /** Rows left out to stay inside the budget; when > 0 a `+N more` row takes the last slot. */
    more: number;
    /** Empty rows that make up a budget the lines do not fill, so the geometry holds. */
    filler: number;
}

/** The lines as drawn rows, one per amount (at least one per line). */
export function legRows(lines: readonly PostingLine[]): LegRow[] {
    return lines.flatMap((line): LegRow[] =>
        line.amounts.length === 0 ? [{line, amount: null, first: true}] : line.amounts.map((amount, i) => ({line, amount, first: i === 0}))
    );
}

/**
 * Fit the lines to the engine's row count (D9): the SPA trusts the engine's
 * number, so more rows than it allowed end in a `+N more` row (taking the last
 * slot), and fewer are padded with empty rows. The band is then exactly the
 * height the window was laid out for.
 */
export function clipLegRows(lines: readonly PostingLine[], budget: number): ClippedLegRows {
    const rows = legRows(lines);
    const room = Math.max(0, Math.floor(budget));
    if (rows.length > room) {
        const kept = Math.max(0, room - 1);
        return {rows: rows.slice(0, kept), more: room === 0 ? 0 : rows.length - kept, filler: 0};
    }
    return {rows, more: 0, filler: room - rows.length};
}

/** A collapsed transfer's end: the half that holds it and its real account. */
interface TransferLegEnd {
    txn: Transaction;
    account: string | null;
}

/**
 * A collapsed transfer row's two real legs (D13), source first: each end's
 * own posting on its real account, read from the half that holds it. An end
 * whose half or account cannot be found is left out.
 */
export function transferLegLines(ends: readonly TransferLegEnd[], options: LegOptions): PostingLine[] {
    return ends.flatMap(({txn, account}) => {
        if (account === null) return [];
        const line = transactionLegs(txn, {...options, grouped: false}).lines.find((candidate) => candidate.account === account);
        return line === undefined ? [] : [line];
    });
}
