// Pure decisions behind the review card: what
// the hero says, which footer is showing, which suggestion chips a card offers
// and where they land, what a similar row will receive, and which stripe a
// journal row wears. No Svelte, no DOM — the `unit` vitest project tests these.

import {
    decToInput,
    emptyPosting,
    formToOps,
    markFor,
    parseAmountInput,
    similarOps,
    REVIEWED_TAG,
    type CardChange,
    type PostingForm,
} from "#lib/api/editMapping.js";
import {accountTypeOf, typeIsA, type AccountClasses} from "#lib/domain/accountClass.js";
import {add, neg, type Dec} from "#lib/domain/money.js";
import type {Amount, ISODate, Posting, Transaction} from "#lib/domain/types.js";
import {txnFlowAmounts, writtenPostings} from "#lib/journal/rowModel.js";
import {dayMonthYear, shortDay} from "#lib/format/dates.js";
import {isIsoDate} from "#lib/url/params.js";
import type {QueueItem, ReviewForm, ReviewTxn, Suggestion} from "./types";

// ---------------------------------------------------------------------------
// Unknown accounts
// ---------------------------------------------------------------------------

/**
 * The client's copy of `checks.rs is_uncategorized`: the last segment is
 * `unknown` or `uncategorized`, or the account is a bare top-level expense or
 * revenue account. The engine's `unknown` flag says whether a TRANSACTION
 * qualifies; the card needs to know WHICH posting, and whether an edit fixed it.
 */
export function isUncategorized(account: string, classes: AccountClasses): boolean {
    const name = account.trim();
    if (name === "") return false;
    const segments = name.toLowerCase().split(":");
    const last = segments[segments.length - 1];
    if (last === "unknown" || last === "uncategorized") return true;
    if (segments.length !== 1) return false;
    const type = accountTypeOf(name, classes);
    return typeIsA(type, "expense") || typeIsA(type, "revenue");
}

/** Whether the card still has an unknown posting: one of its rows, or one an `=` rule generated (which only the rule can fix). */
export function hasUnknown(txn: Transaction, form: ReviewForm, classes: AccountClasses): boolean {
    if (form.postings.some((row) => isUncategorized(row.account, classes))) return true;
    return txn.postings.some((posting) => posting.generated !== undefined && isUncategorized(posting.account, classes));
}

// ---------------------------------------------------------------------------
// The hero
// ---------------------------------------------------------------------------

/** Money out (neutral), money in (success), or a move between the user's own accounts (info). */
export type HeroTone = "out" | "in" | "transfer";

export interface Hero {
    /** The description before `|`. */
    payee: string;
    /** The note after `|`, or "". */
    note: string;
    /** The displayed magnitudes (`txnFlowAmounts`), one per commodity. */
    amounts: Amount[];
    tone: HeroTone;
    /** "from Chase Sapphire" / "to Checking", or null when no balance-sheet leg says. */
    funding: {preposition: "from" | "to"; account: string} | null;
}

const BALANCE_SHEET: ReadonlySet<string> = new Set(["asset", "cash", "liability", "equity", "conversion"]);

/** Split `payee | note` the way hledger does (the first `|`). */
export function splitDescription(description: string): {payee: string; note: string} {
    const bar = description.indexOf("|");
    if (bar < 0) return {payee: description.trim(), note: ""};
    return {payee: description.slice(0, bar).trim(), note: description.slice(bar + 1).trim()};
}

/**
 * The hero: who, and how much moved on the user's own (balance-sheet) accounts.
 *
 * The sign and amount come from the NET of the balance-sheet postings per
 * commodity, never from the transaction's mix of account types: a stock sale
 * with a broker fee has an expense leg, yet it is money IN to the cash account.
 * Priced legs (an `@`/`@@` cost, the shares bought or sold) are left out of the
 * net whenever any other balance-sheet leg exists, so the sale reads as the cash
 * it brought in rather than as "−10 AAPL". A move between the user's own
 * accounts nets to zero and reads as a transfer.
 */
export function heroOf(txn: Transaction, classes: AccountClasses): Hero {
    const written = writtenPostings(txn);
    const typed = written.map((posting) => ({posting, type: accountTypeOf(posting.account, classes)}));
    const {payee, note} = splitDescription(txn.description);
    const sheet = typed.filter(({type}) => type !== null && BALANCE_SHEET.has(type)).map(({posting}) => posting);
    if (sheet.length === 0) {
        const isRevenue = typed.some(({type}) => typeIsA(type, "revenue"));
        const isExpense = typed.some(({type}) => typeIsA(type, "expense"));
        return {payee, note, amounts: txnFlowAmounts(txn), tone: isRevenue && !isExpense ? "in" : "out", funding: null};
    }
    const priced = (posting: Posting): boolean => posting.amounts.length > 0 && posting.amounts.every((amount) => amount.cost !== undefined);
    const unpriced = sheet.filter((posting) => !priced(posting));
    const base = unpriced.length > 0 ? unpriced : sheet;
    const net = new Map<string, Amount>();
    for (const amount of base.flatMap((posting) => posting.amounts)) {
        const seen = net.get(amount.commodity);
        net.set(
            amount.commodity,
            seen === undefined ? {commodity: amount.commodity, qty: amount.qty, style: amount.style} : {...seen, qty: add(seen.qty, amount.qty)}
        );
    }
    const moved = [...net.values()].filter((amount) => amount.qty.m !== 0n);
    const tone: HeroTone = moved.length === 0 ? "transfer" : moved.every((a) => a.qty.m > 0n) ? "in" : moved.every((a) => a.qty.m < 0n) ? "out" : "transfer";
    const sign = (posting: Posting): number => {
        const first = posting.amounts[0];
        return first === undefined ? 0 : first.qty.m < 0n ? -1 : first.qty.m > 0n ? 1 : 0;
    };
    // Money out leaves a balance-sheet account (negative); money in lands in one (positive).
    const leg = tone === "in" ? base.find((posting) => sign(posting) > 0) : base.find((posting) => sign(posting) < 0);
    return {
        payee,
        note,
        amounts: moved.length === 0 ? txnFlowAmounts(txn) : moved.map((amount) => (amount.qty.m < 0n ? {...amount, qty: neg(amount.qty)} : amount)),
        tone,
        funding: leg === undefined ? null : {preposition: tone === "in" ? "to" : "from", account: leg.account},
    };
}

/** An ISO date as UTC midnight, read back only through UTC getters or a UTC formatter. */
function utcDay(date: ISODate): Date {
    const [y, m, d] = date.split("-").map(Number);
    return new Date(Date.UTC(y ?? 1970, (m ?? 1) - 1, d ?? 1));
}

/** `2026-10-12` → "Oct 12, 2026", read as a calendar date (never shifted by the zone). */
export function longDate(date: ISODate): string {
    return dayMonthYear(date);
}

/** `2026-10-12` → "Oct 12" in `today`'s year, else "Oct 12, 2025". */
export function shortDate(date: ISODate, today: ISODate): string {
    return shortDay(date, today);
}

// ---------------------------------------------------------------------------
// The details row
// ---------------------------------------------------------------------------

/** Whether `form` changes a header field the details row edits: the date, the secondary date, the status or the code. */
export function detailsDirty(original: ReviewForm, form: ReviewForm): boolean {
    return form.date.trim() !== original.date || form.date2.trim() !== original.date2 || form.status !== original.status || form.code.trim() !== original.code;
}

/**
 * The collapsed details line, part by part: "Oct 12, 2026", then
 * "secondary Oct 14, 2026", the status when it is marked, and "#1042" — from
 * the FORM, so an edit shows. A date that is not a whole ISO day (a cleared
 * field) reads "no date".
 */
export function detailsSummary(form: ReviewForm): string[] {
    const day = (date: string): string => (isIsoDate(date.trim()) ? longDate(date.trim()) : "no date");
    const parts = [day(form.date)];
    if (form.date2.trim() !== "") parts.push(`secondary ${day(form.date2)}`);
    if (form.status !== "unmarked") parts.push(form.status);
    if (form.code.trim() !== "") parts.push(`#${form.code.trim()}`);
    return parts;
}

// ---------------------------------------------------------------------------
// The balancing leg's hint
// ---------------------------------------------------------------------------

/**
 * The placeholder of posting row `at` when its amount is blank: what that leg
 * will balance to, as "auto · -6.75", so the user sees the value while the
 * field stays blank (and the leg stays elided).
 *
 * - Worked out from the form when it can be: `at` is the one blank row with
 *   an account, and every other such row is a plain amount (regular, no cost)
 *   in one commodity. So the hint follows an amount being typed elsewhere.
 * - Otherwise the engine's inferred value (`PostingForm.inferred`), but only
 *   while no other row's amount or commodity differs from `original`; with
 *   one changed it may no longer hold.
 * - Else plain "auto".
 */
export function balancingHint(original: readonly PostingForm[], postings: readonly PostingForm[], at: number): string {
    const row = postings[at];
    if (row === undefined || row.amount.trim() !== "") return "auto";
    const others = postings.filter((other, index) => index !== at && other.account.trim() !== "");
    const amounts = others.map((other) => parseAmountInput(other.amount, markFor(other.commodity)));
    const commodities = new Set(others.map((other) => other.commodity.trim()));
    const plain = others.every((other) => other.type === "regular" && other.cost === null);
    const sameCommodity = commodities.size === 1 && (row.commodity.trim() === "" || commodities.has(row.commodity.trim()));
    if (row.type === "regular" && plain && sameCommodity && others.length > 0 && amounts.every((amount) => amount !== null)) {
        // At least the precision the engine showed for this leg: 7.5 against a $6.75 leg reads -7.50.
        const mark = markFor(row.commodity.trim() || [...commodities][0]);
        const shown = parseAmountInput(row.inferred ?? "", mark)?.p ?? 0;
        const total = amounts.reduce<Dec>((sum, amount) => add(sum, amount ?? {m: 0n, p: 0}), {m: 0n, p: shown});
        return `auto · ${decToInput(neg(total), mark)}`;
    }
    const unchanged = postings.every(
        (other, index) =>
            index === at || (original[index] !== undefined && original[index].amount === other.amount && original[index].commodity === other.commodity)
    );
    return unchanged && original.length === postings.length && row.elided === true && row.inferred !== undefined && row.inferred !== ""
        ? `auto · ${row.inferred}`
        : "auto";
}

// ---------------------------------------------------------------------------
// The footer
// ---------------------------------------------------------------------------

/** The four footer states, in D7's table order. */
export type FooterState = "clean" | "clean-unknown" | "dirty" | "dirty-unknown";

export function footerState(dirty: boolean, unknown: boolean): FooterState {
    if (dirty) return unknown ? "dirty-unknown" : "dirty";
    return unknown ? "clean-unknown" : "clean";
}

/** Whether a card's form differs from its transaction BY VALUE (typing a change and undoing it is clean again). */
export function isDirty(txn: Transaction, form: ReviewForm): boolean {
    return formToOps(txn, form).length > 0;
}

// ---------------------------------------------------------------------------
// Suggestion chips
// ---------------------------------------------------------------------------

export interface Chips {
    /** The suggestions shown, best first (at most 3). */
    chips: Suggestion[];
    /** The form row a chip fills, or null when nothing to fill (no chips). */
    target: number | null;
    /** The chip selected when the card appears: the top one when it is strong, else none. */
    initial: number | null;
    /** "fix": an unknown row awaits a category. "usually": a categorised card that disagrees with strong precedent. */
    mode: "fix" | "usually";
}

const NO_CHIPS: Chips = {chips: [], target: null, initial: null, mode: "fix"};

/**
 * The chips a card offers, from its ORIGINAL transaction (so a chip does not
 * vanish the moment it is accepted).
 *
 * - An unknown card offers its suggestions on the first unknown row; the top
 *   one is pre-selected (⌘⇧↵ takes it) only when it is strong (≥ 50%).
 * - A categorised card (Recents) offers a chip only when a strong suggestion
 *   disagrees with its category ("usually food:coffee"), never pre-selected,
 *   so the one-keystroke path cannot recategorise a card by accident.
 */
export function chipsFor(item: QueueItem, original: ReviewForm, classes: AccountClasses): Chips {
    const rows = original.postings;
    const unknownRow = rows.findIndex((row) => isUncategorized(row.account, classes));
    if (unknownRow >= 0) {
        const chips = item.suggestions.filter((suggestion) => !isUncategorized(suggestion.account, classes)).slice(0, 3);
        if (chips.length === 0) return NO_CHIPS;
        return {chips, target: unknownRow, initial: chips[0]?.strong === true ? 0 : null, mode: "fix"};
    }
    const categoryRow = rows.findIndex((row) => {
        const type = accountTypeOf(row.account, classes);
        return typeIsA(type, "expense") || typeIsA(type, "revenue");
    });
    const top = item.suggestions[0];
    if (categoryRow < 0 || top === undefined || !top.strong || rows.some((row) => row.account === top.account)) return NO_CHIPS;
    return {chips: [top], target: categoryRow, initial: null, mode: "usually"};
}

/** Tab on the chip row's account field: the chip it moves to (top → alt 1 → alt 2 → top). */
export function cycleChip(chips: readonly Suggestion[], selected: number | null, fieldValue: string): number | null {
    if (chips.length === 0) return null;
    if (selected === null) return 0;
    // Only advance once the field already shows the selected chip: the first
    // Tab fills it in, the next ones cycle (the account combobox's own rule).
    return fieldValue.trim() === chips[selected]?.account ? (selected + 1) % chips.length : selected;
}

/**
 * The form with `chip` accepted on row `target`: its account, and — when the
 * card has not been renamed yet — the rename precedent carries.
 */
export function acceptChip(original: Transaction, form: ReviewForm, target: number, chip: Suggestion): ReviewForm {
    const postings = form.postings.map((row, at) => (at === target ? {...row, account: chip.account} : row));
    const renamed = form.description.trim() !== original.description;
    const description = chip.description !== null && !renamed ? chip.description : form.description;
    return {...form, postings, description};
}

/** "food:coffee" for "expenses:food:coffee": the chip's short name. */
export function shortAccount(account: string): string {
    const at = account.indexOf(":");
    return at < 0 ? account : account.slice(at + 1);
}

/** "83%" from basis points. */
export function percent(confidence: number): string {
    return `${Math.round(confidence / 100)}%`;
}

// ---------------------------------------------------------------------------
// Similar rows
// ---------------------------------------------------------------------------

/** What one similar row will receive, for its chips. */
export interface SimilarRow {
    txn: ReviewTxn;
    /** The ops that apply the card's change to it (never a reviewed tag). */
    ops: ReturnType<typeof similarOps>;
    /** The new description, when it gets one. */
    rename: string | null;
    /** `[from, to]` for every account it moves. */
    moves: [string, string][];
    /** It is also in this run's queue (its card will arrive already fixed). */
    inQueue: boolean;
}

/**
 * The similar section's rows for the card's current change: each candidate
 * that `change` actually applies to, with exactly what it would receive.
 * A null change (nothing applicable edited yet) lists every candidate with
 * nothing to receive, so the section can show its count before an edit.
 */
export function similarRows(candidates: readonly ReviewTxn[], inQueue: readonly number[], change: CardChange | null): SimilarRow[] {
    const queued = new Set(inQueue);
    const rows: SimilarRow[] = [];
    for (const txn of candidates) {
        const base = {txn, inQueue: queued.has(txn.txn.index)};
        if (change === null) {
            rows.push({...base, ops: [], rename: null, moves: []});
            continue;
        }
        const ops = similarOps(txn.txn, change);
        if (ops.length === 0) continue;
        const rename = ops.some((op) => op.op === "setDescription") ? change.description : null;
        const moves: [string, string][] = [];
        for (const posting of writtenPostings(txn.txn)) {
            const to = change.accounts.get(posting.account);
            if (to !== undefined && !moves.some(([from]) => from === posting.account)) moves.push([posting.account, to]);
        }
        rows.push({...base, ops, rename, moves});
    }
    return rows;
}

/** The tri-state header checkbox: none, some (indeterminate) or all of the rows checked. */
export function checkState(rows: readonly SimilarRow[], checked: ReadonlySet<number>): "none" | "some" | "all" {
    const count = rows.filter((row) => checked.has(row.txn.txn.index)).length;
    if (count === 0) return "none";
    return count === rows.length ? "all" : "some";
}

/** "apply: description + account" — what the section's header says the change is. */
export function changeSummary(change: CardChange | null): string {
    if (change === null) return "";
    const parts = [];
    if (change.description !== null) parts.push("description");
    if (change.accounts.size > 0) parts.push(change.accounts.size === 1 ? "account" : "accounts");
    return parts.join(" + ");
}

// ---------------------------------------------------------------------------
// The reviewed tag, read back
// ---------------------------------------------------------------------------

export type ReviewBadge = {kind: "reviewed"; on: ISODate | null; label: string} | {kind: "ignored"; label: string} | {kind: "unreviewed"; label: string};

/** The modal's badge: "Reviewed Oct 30" ("Reviewed Oct 30, 2025" in another year), "Ignored" or "Unreviewed". Header tags only. */
export function reviewBadge(tags: readonly (readonly [string, string])[], today: ISODate): ReviewBadge {
    const tag = tags.find(([name]) => name === REVIEWED_TAG);
    if (tag === undefined) return {kind: "unreviewed", label: "Unreviewed"};
    const value = tag[1].trim();
    if (value === "ignore") return {kind: "ignored", label: "Ignored"};
    if (/^\d{4}-\d{2}-\d{2}$/.test(value)) return {kind: "reviewed", on: value, label: `Reviewed ${shortDay(value, today)}`};
    return {kind: "reviewed", on: null, label: "Reviewed"};
}

// ---------------------------------------------------------------------------
// Single mode: the Mark reviewed checkbox
// ---------------------------------------------------------------------------

/**
 * The single card's Mark reviewed checkbox, read from the FORM's tag chips,
 * which is what a save writes: checked when the form carries a `reviewed:`
 * tag, labelled "Ignored" when that tag says `ignore`.
 */
export function reviewedBox(form: ReviewForm): {checked: boolean; label: string} {
    const tag = form.tags.find(([name]) => name === REVIEWED_TAG);
    return {checked: tag !== undefined, label: tag?.[1].trim() === "ignore" ? "Ignored" : "Mark reviewed"};
}

/**
 * The tags after toggling the checkbox. Unchecking removes the tag.
 * Checking puts back the one the transaction had (so its date, or `ignore`,
 * is kept), else stamps `today`.
 */
export function toggleReviewed(form: ReviewForm, original: ReviewForm, today: ISODate): [string, string][] {
    if (reviewedBox(form).checked) return form.tags.filter(([name]) => name !== REVIEWED_TAG);
    const had = original.tags.find(([name]) => name === REVIEWED_TAG);
    return [...form.tags, [REVIEWED_TAG, had?.[1] ?? today]];
}

// ---------------------------------------------------------------------------
// Add mode
// ---------------------------------------------------------------------------

/** The index an add card's transaction carries: it is in no file yet. */
export const NEW_TXN = -1;

/** The card a new transaction starts as: today, unmarked, nothing else. Not editable as a transaction (no fingerprint). */
export function blankItem(today: ISODate): QueueItem {
    return {
        txn: {index: NEW_TXN, date: today, status: "unmarked", description: "", code: "", comment: "", tags: [], postings: []},
        flags: [],
        unknown: false,
        reviewed: false,
        fingerprint: null,
        key: null,
        suggestions: [],
    };
}

/** The add card's form: today, unmarked, two blank posting rows. */
export function blankReviewForm(today: ISODate, defaultCommodity: string): ReviewForm {
    return {
        date: today,
        date2: "",
        status: "unmarked",
        code: "",
        description: "",
        comment: "",
        tags: [],
        postings: [emptyPosting(defaultCommodity), emptyPosting(defaultCommodity)],
    };
}

/** The add card's form with what `seed` knows: its day, and the account and amount on the second row. */
export function seededReviewForm(blank: ReviewForm, seed: {date: ISODate; account: string; commodity: string; amount: string} | null): ReviewForm {
    if (seed === null) return blank;
    const [category, other] = blank.postings;
    const {account, commodity, amount} = seed;
    return {
        ...blank,
        date: seed.date,
        postings: [
            {...category, commodity},
            {...other, account, commodity, amount},
        ],
    };
}

/** Whether an add card has anything typed in it (it is dirty against the form it opened with). */
export function addDirty(blank: ReviewForm, form: ReviewForm): boolean {
    return JSON.stringify(blank) !== JSON.stringify(form);
}

/**
 * The add card's chips: the payee's suggestions, on the first posting
 * row, which is where its category goes. The top one is pre-selected when
 * it is strong, as on an unknown card.
 */
export function addChips(item: QueueItem, classes: AccountClasses): Chips {
    const chips = item.suggestions.filter((suggestion) => !isUncategorized(suggestion.account, classes)).slice(0, 3);
    if (chips.length === 0) return NO_CHIPS;
    return {chips, target: 0, initial: chips[0]?.strong === true ? 0 : null, mode: "fix"};
}

/**
 * The form with an add card's chip accepted on row `target`: its account,
 * and, when a recurring charge backs it, that charge's amount on the
 * row and its funding account on the first other row with no account. Only
 * blank fields are filled: what the user typed stays.
 */
export function acceptAddChip(form: ReviewForm, target: number, chip: Suggestion): ReviewForm {
    const fill = chip.recurring;
    const funding = fill === undefined ? -1 : form.postings.findIndex((row, at) => at !== target && row.account.trim() === "");
    const postings = form.postings.map((row, at): PostingForm => {
        if (at === target) {
            const amount =
                fill !== undefined && row.amount.trim() === ""
                    ? {amount: decToInput(fill.amount.qty, markFor(fill.amount.commodity)), commodity: fill.amount.commodity}
                    : {};
            return {...row, account: chip.account, ...amount};
        }
        return at === funding && fill !== undefined ? {...row, account: fill.account} : row;
    });
    const description = chip.description !== null && form.description.trim() === "" ? chip.description : form.description;
    return {...form, postings, description};
}

/** "$15.49 from liabilities:visa": what accepting a recurring chip fills in. */
export function recurringLabel(chip: Suggestion): string | null {
    const fill = chip.recurring;
    if (fill === undefined) return null;
    const qty = decToInput(fill.amount.qty, markFor(fill.amount.commodity));
    const amount = fill.amount.commodity.length === 1 ? `${fill.amount.commodity}${qty}` : `${qty} ${fill.amount.commodity}`;
    return `${amount} from ${fill.account}`;
}

// ---------------------------------------------------------------------------
// Journal row stripes
// ---------------------------------------------------------------------------

export type RowMarker = "unknown" | "unreviewed" | null;

/** `date` minus `days` calendar days, as an ISO date. */
export function minusDays(date: ISODate, days: number): ISODate {
    const at = utcDay(date);
    at.setUTCDate(at.getUTCDate() - days);
    return at.toISOString().slice(0, 10);
}

/**
 * A journal row's stripe: amber when unknown, faint when unreviewed — each
 * only inside the review window (`today − maxDays` … `today`, inclusive; 0 =
 * no lower bound), so old history and future-dated rows stay clean and the
 * faint stripe marks exactly what Check new entries would pick up. A reconciled
 * row has been checked against the bank, so only an unknown category marks it.
 */
export function rowMarker(
    row: {txn: {date: ISODate}; unknown: boolean; reviewed: boolean; reconciled?: boolean},
    today: ISODate,
    maxDays: number,
    enabled: boolean
): RowMarker {
    if (!enabled) return null;
    const date = row.txn.date;
    if (date > today || (maxDays > 0 && date < minusDays(today, maxDays))) return null;
    if (row.unknown) return "unknown";
    return row.reviewed || row.reconciled === true ? null : "unreviewed";
}

const STRIPE: Record<Exclude<RowMarker, null>, string> = {
    unknown: "color-mix(in oklab, var(--color-warning) 80%, transparent)",
    unreviewed: "color-mix(in oklab, var(--color-base-content) 15%, transparent)",
};

/**
 * The first cell's `box-shadow` for a row: the 3px review stripe at the very
 * edge, and the cursor's 3px primary rule INSIDE it — two stacked inset
 * layers, so neither hides the other. A real border would not paint:
 * daisyUI tables are `border-collapse: separate`.
 */
export function rowShadow(marker: RowMarker, cursor: boolean): string {
    const layers: string[] = [];
    if (marker !== null) layers.push(`inset 3px 0 0 0 ${STRIPE[marker]}`);
    if (cursor) layers.push(`inset ${marker === null ? 3 : 6}px 0 0 0 var(--color-primary)`);
    return layers.length === 0 ? "none" : layers.join(", ");
}

/** The stripe's colour alone, for the narrow layout's card edge. */
export function stripeColor(marker: Exclude<RowMarker, null>): string {
    return STRIPE[marker];
}
