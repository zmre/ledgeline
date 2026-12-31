// The arithmetic of ticking entries off a statement, and which of them to show.
// Pure: the page's store (`sheet.svelte.ts`) holds the state, and the engine
// works the sum out again before anything is written.

import {add, cmp, sub, type Dec} from "#lib/domain/money.js";
import {addDays} from "#lib/reports/periods.js";
import type {LostTick, Session, SessionRow} from "./types";
import {asPrinted, size} from "./words";

export type Ticks = ReadonlySet<string>;

export const exactly = (ids: Iterable<string>): Ticks => new Set(ids);

/** `ticks` with `ids` ticked, or unticked. */
export function withTicks(ticks: Ticks, ids: Iterable<string>, on: boolean): Ticks {
    const next = new Set(ticks);
    for (const id of ids) {
        if (on) next.add(id);
        else next.delete(id);
    }
    return next;
}

/** An unticked row belongs to no sum, so the ticked ones carry the running balance. */
export function sumTicked(opening: Dec, rows: readonly SessionRow[], ticked: ReadonlySet<string>): Dec {
    return rows.reduce((sum, row) => (ticked.has(row.id) ? add(sum, row.quantity) : sum), opening);
}

/** The balance after each ticked row, in the order shown: it follows the statement line by line. */
export function balancesOf(opening: Dec, rows: readonly SessionRow[], ticked: ReadonlySet<string>): Map<string, Dec> {
    const balances = new Map<string, Dec>();
    let running = opening;
    for (const row of rows) {
        if (!ticked.has(row.id)) continue;
        running = add(running, row.quantity);
        balances.set(row.id, running);
    }
    return balances;
}

/** The statement less what is ticked, in the journal's sign; null while there is no statement figure. */
export function differenceOf(session: Session, statement: Dec | null, ticked: ReadonlySet<string>): Dec | null {
    if (statement === null) return null;
    return sub(asPrinted(statement, session.owed), sumTicked(session.opening, session.rows, ticked));
}

// --- What is shown ---------------------------------------------------------

export type SectionKey = "waiting" | "older" | "early" | "current" | "after";

export interface Section {
    key: SectionKey;
    /** The rows to draw. */
    rows: SessionRow[];
    /** The rows folded away, which are never in the way of finishing. */
    folded: SessionRow[];
}

/** How many of a section are drawn, until more are asked for. */
export type Shown = Partial<Record<SectionKey, number>>;

/** How many entries still waiting from before are shown before the rest fold. */
export const WAITING_SHOWN = 20;
/** How many more "Show" brings out at a time: ten thousand old entries would hold the page up. */
export const SHOW_STEP = 200;
/** A first statement with more rows than this shows only its last weeks. */
const FIRST_ROWS = 60;
/** How far back a first statement's rows are shown, in days. */
const FIRST_DAYS = 45;

const NONE: ReadonlySet<string> = new Set();

function fold(key: SectionKey, rows: SessionRow[], revealed: ReadonlySet<string>, drawn: (at: number) => boolean): Section {
    const [out, folded]: [SessionRow[], SessionRow[]] = [[], []];
    rows.forEach((row, at) => (drawn(at) || revealed.has(row.id) ? out : folded).push(row));
    return {key, rows: out, folded};
}

const byDay = (a: SessionRow, b: SessionRow): number => (a.date < b.date ? -1 : a.date > b.date ? 1 : a.index - b.index);

/**
 * The rows in the order a person checks them: what was left over from before,
 * then this statement's days, then what is dated just after it. What nobody has
 * time to go through is folded into one line: entries in periods already closed
 * that were never reconciled, all but the newest left-overs, and on an account's
 * first statement everything but its last weeks. `revealed` are drawn wherever
 * they are, without bringing out what is folded around them.
 */
export function sectionsOf(session: Session, shown: Shown = {}, revealed: ReadonlySet<string> = NONE): Section[] {
    const of = (group: SessionRow["group"]) => session.rows.filter((row) => row.group === group).sort(byDay);
    const waiting = of("waiting");
    const current = of("current");
    const first = session.previous === null && current.length > FIRST_ROWS;
    const from = addDays(session.date, -FIRST_DAYS);
    const early = first ? current.filter((row) => row.date < from) : [];
    /** The newest are drawn and the rest fold above them. */
    const newest = (key: SectionKey, rows: SessionRow[], count = shown[key] ?? 0): Section => {
        const cut = rows.length - count;
        return fold(key, rows, revealed, (at) => at >= cut);
    };
    const next = shown.after ?? 0;
    const sections: Section[] = [
        newest("waiting", waiting, shown.waiting ?? WAITING_SHOWN),
        newest("older", of("older")),
        newest("early", early),
        {key: "current", rows: early.length === 0 ? current : current.filter((row) => row.date >= from), folded: []},
        fold("after", of("after"), revealed, (at) => at < next),
    ];
    return sections.filter((section) => section.rows.length + section.folded.length > 0);
}

/** What was found, as one section: the first `count` are drawn. */
export const foundSection = (rows: SessionRow[], count: number, revealed: ReadonlySet<string> = NONE): Section =>
    fold("current", rows, revealed, (at) => at < count);

/** Whether a row can be on this statement: one dated after it can't, until its date is changed. */
export const tickable = (row: SessionRow): boolean => row.group !== "after";

// --- Finding ----------------------------------------------------------------

/**
 * The rows `query` means: an amount finds the entries of exactly that size
 * whichever way it is signed, and anything else is looked for in the payee, the
 * number and the other accounts.
 */
export function find(rows: readonly SessionRow[], query: string, amount: Dec | null): SessionRow[] {
    const text = query.trim().toLowerCase();
    if (text === "") return [];
    if (amount !== null) {
        const wanted = size(amount);
        const exact = rows.filter((row) => cmp(size(row.quantity), wanted) === 0 || row.code === query.trim());
        if (exact.length > 0) return exact;
    }
    return rows.filter((row) => [row.description, row.code, ...row.others].some((part) => part.toLowerCase().includes(text)));
}

// --- Keeping ticks while the books change -----------------------------------

/** What a change made from this page does to its rows. */
export interface Expected {
    /** The entry being edited, by its place in the journal. */
    edited?: number | null;
    /** An entry this brings onto the statement is on it. */
    tickNew?: boolean;
}

export interface Carried {
    ticked: Set<string>;
    lost: LostTick[];
}

/** The part of an id that entries saying the same share; after it is which of them one is, in order. */
const alike = (id: string): string => id.split("#", 1)[0];

/**
 * `rows` with the ids they would have had without `gone`: those that said the
 * same as one of `gone` and came after it are one place further up.
 */
function renumbered(rows: readonly SessionRow[], gone: ReadonlySet<SessionRow>): [SessionRow, string][] {
    const counts = new Map<string, number>();
    return rows
        .filter((row) => !gone.has(row))
        .map((row) => {
            const same = alike(row.id);
            const n = (counts.get(same) ?? 0) + 1;
            counts.set(same, n);
            return [row, n === 1 ? same : `${same}#${n}`];
        });
}

/**
 * The ticks of `before` in `after`, the same account read again. A tick stays
 * with its entry wherever that has moved to, and with entries that say the same
 * it is on as many of them as before. One whose entry was changed or deleted is
 * `lost`, unless it is `edited`: the entry the user has just put right here,
 * whose tick follows it. An entry that wasn't there before starts as the engine
 * says, or ticked with `tickNew`: it was added, or dated onto the statement,
 * from this page.
 */
export function carry(before: Session, after: Session, ticked: ReadonlySet<string>, {edited = null, tickNew = false}: Expected = {}): Carried {
    const now = new Map(after.rows.map((row) => [row.id, row]));
    const then = new Set(before.rows.map((row) => row.id));
    const fresh = after.rows.filter((row) => !then.has(row.id));
    const next = new Set<string>();
    const lost: LostTick[] = [];
    const lose = ({id, date, quantity, description}: SessionRow): void => void lost.push({id, date, quantity, description});
    const saying = (rows: readonly SessionRow[], row: SessionRow): number => rows.filter((other) => alike(other.id) === alike(row.id)).length;
    const changed = new Set(before.rows.filter((row) => row.index === edited && saying(after.rows, row) < saying(before.rows, row)));
    for (const row of changed) {
        if (!ticked.has(row.id)) continue;
        // A new date can move the entry in its file, and then it is the only new one.
        const is = fresh.find((other) => other.index === edited && other.posting === row.posting) ?? (fresh.length === 1 ? fresh[0] : undefined);
        if (is !== undefined && tickable(is)) next.add(is.id);
        else lose(row);
    }
    const missing: SessionRow[] = [];
    for (const [row, id] of renumbered(before.rows, changed)) {
        if (!ticked.has(row.id)) continue;
        const same = now.get(id);
        if (same === undefined) missing.push(row);
        else if (tickable(same)) next.add(id);
    }
    const free = new Map<string, string[]>();
    if (missing.length > 0)
        for (const {id} of after.rows.filter((row) => tickable(row) && !next.has(row.id))) free.set(alike(id), [...(free.get(alike(id)) ?? []), id]);
    for (const row of missing) {
        const twin = free.get(alike(row.id))?.shift();
        if (twin === undefined) lose(row);
        else next.add(twin);
    }
    for (const row of fresh) if ((row.ticked || tickNew) && tickable(row)) next.add(row.id);
    return {ticked: next, lost};
}

// --- An account's first statement -------------------------------------------

export interface StartingPoint {
    /** `cleared`: what is already marked; `all`: every entry through the day. */
    which: "cleared" | "all";
    ids: string[];
    /** What they come to, as the statement prints it. */
    statement: Dec;
}

/**
 * Where an account that was never reconciled could start: what its cleared
 * entries come to, or with none marked, all of them. The user only has to say
 * whether a statement agrees.
 */
export function startingPoint(session: Session): StartingPoint | null {
    if (session.previous !== null) return null;
    const rows = session.rows.filter(tickable);
    if (rows.length === 0) return null;
    const cleared = rows.filter((row) => row.status === "cleared");
    const chosen = cleared.length > 0 ? cleared : rows;
    const sum = sumTicked(session.opening, chosen, new Set(chosen.map((row) => row.id)));
    return {which: cleared.length > 0 ? "cleared" : "all", ids: chosen.map((row) => row.id), statement: asPrinted(sum, session.owed)};
}
