// What the reconcile routes answer, decoded
// (`crates/ledgeline-server/src/reconcile_api.rs`, whose module docs hold a
// worked example of every route).
//
// Signs: a field named `statement` is what the statement PRINTS, so on a card a
// positive number is money owed. Every other amount has the journal's own sign.
// `show.ts` turns the second into the first for the page.

import type {Dec} from "#lib/domain/money.js";
import type {ISODate, TxnStatus} from "#lib/domain/types.js";

export type AccountKind = "bank" | "card" | "other";

/** One account and commodity that could have a statement. */
export interface ReconcileAccount {
    account: string;
    commodity: string;
    kind: AccountKind;
    owed: boolean;
    /** The newest statement, or null when there never was one. */
    reconciled: {date: ISODate; statement: Dec | null; state: "matches" | "changed" | "unknown"; off: Dec | null; index: number} | null;
    /** Any statement of it no longer matches, not only the newest. */
    changed: boolean;
    entriesSince: number;
    balance: Dec;
    lastEntry: ISODate | null;
    draft: {date: ISODate; ticked: number} | null;
}

export interface ReconcileAccounts {
    generation: string;
    canFinish: boolean;
    suggestedDate: ISODate;
    accounts: ReconcileAccount[];
}

export type RowGroup = "waiting" | "older" | "current" | "after";

/** One posting that could be on the statement. `id` is what a tick is kept under. */
export interface SessionRow {
    id: string;
    index: number;
    posting: number;
    fingerprint: string | null;
    date: ISODate;
    description: string;
    code: string;
    account: string;
    others: string[];
    quantity: Dec;
    group: RowGroup;
    ticked: boolean;
    status: TxnStatus;
    fromBank: boolean;
    locked: "csv" | "outsideFolder" | "readOnly" | null;
}

export interface LostTick {
    id: string;
    date: ISODate;
    quantity: Dec;
    description: string;
}

export interface Session {
    generation: string;
    account: string;
    commodity: string;
    date: ISODate;
    inclusive: boolean;
    owed: boolean;
    previous: {date: ISODate; statement: Dec | null} | null;
    opening: Dec;
    statement: Dec | null;
    revision: string;
    /** The account to offer an adjustment against. */
    adjustAgainst: string;
    rows: SessionRow[];
    draft: {date: ISODate; reopen: ISODate | null; statement: Dec | null; ticked: string[]; lost: LostTick[]} | null;
}

/** What is ticked and what the statement says: a draft's body, and with more, `explain`'s and `finish`'s. */
export interface Ticking {
    account: string;
    commodity: string;
    date: ISODate;
    inclusive: boolean;
    reopen: ISODate | null;
    statement: Dec | null;
    ticked: string[];
    /** Ticks whose entry is gone, sent with a draft so that they stay named until the user has seen them. */
    lost?: string[];
}

export type Fix =
    | {type: "tick" | "untick"; ids: string[]}
    | {type: "show"}
    | {type: "delete"; index: number; fingerprint: string | null}
    | {type: "statement"; statement: Dec}
    | {type: "date"; date: ISODate}
    | {type: "add"; quantity: Dec}
    | {type: "changed"};

export interface Explanation {
    kind: string;
    /** Known, not guessed. Everything else is a question and is shown as one. */
    fact: boolean;
    message: string;
    entries: {index: number; fingerprint: string | null; date: ISODate; description: string}[];
    fix: Fix;
}

export interface Explained {
    difference: Dec;
    explanations: Explanation[];
    /** The search stopped early: say so, rather than that nothing was found. */
    partial: boolean;
    exact: {which: "cleared" | "fromBank" | "clearedOrFromBank" | "all"; ids: string[]} | null;
    revision: string;
}

export interface Finished {
    account: string;
    commodity: string;
    date: ISODate;
    statement: Dec;
    ticked: number;
    marked: number;
    outstanding: number;
    index: number;
}

/** A reconciled period a change reaches. */
export interface Affected {
    account: string;
    commodity: string;
    date: ISODate;
    /** How far the statement would be from its entries. */
    statementOff: Dec;
    /** How far hledger would find the balance off: not zero, and it refuses the journal. */
    bookOff: Dec;
    /** The change deletes the entry that closed the period. */
    removed: boolean;
    /** The account's newest statement, so it can be done again. */
    newest: boolean;
}

export interface Checked {
    affected: Affected[];
    canSetAside: boolean;
    why: string | null;
}

export interface LikelyCause {
    index: number;
    fingerprint: string | null;
    date: ISODate;
    description: string;
    quantity: Dec;
    uncleared: boolean;
    likeIndex: number | null;
    whole: boolean;
}

/** A period that no longer matches what was on its statement. */
export interface ChangedPeriod {
    account: string;
    commodity: string;
    date: ISODate;
    index: number;
    statement: Dec | null;
    off: Dec;
    likely: LikelyCause[];
}
