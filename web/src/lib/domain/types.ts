// Frozen domain types — Ledgeline's stable data model.
// Only lib/api/normalize.ts may construct these from hledger wire JSON.
// Pure TS: no Svelte/DOM imports (ports to Rust later).

import type {Dec} from "./money";
import type {AmountStyle} from "#ui/money/format.js";

/** "YYYY-MM-DD" — always compared lexically, never via `new Date(...)`. */
export type ISODate = string;

export type TxnStatus = "unmarked" | "pending" | "cleared";

// Shared with the other SPAs (`#ui/money/format`).
export type {AmountStyle} from "#ui/money/format.js";

export interface Amount {
    commodity: string;
    qty: Dec;
    style: AmountStyle;
    /**
     * Cost/price annotation (`@` per-unit when `per`, `@@` total otherwise).
     * `qty` is ALWAYS the unsigned magnitude: the normalizer canonicalizes
     * hledger 1.52's signed `@@`/inferred totals to their absolute value, so
     * consumers apply the posting amount's sign themselves.
     */
    cost?: {commodity: string; qty: Dec; per: boolean};
    /**
     * A lot annotation (`{2026-01-15, "L1", $50}`): every part
     * optional, `{}` has none. On a served amount lot tracking may have
     * inferred it (the lot a sale took); on a posting's `written` amounts it
     * is exactly what the file says. `cost.per` false is a `{{TOTAL}}`.
     */
    lot?: AmountLot;
}

/** A lot annotation's parts ({@link Amount.lot}). */
export interface AmountLot {
    date?: ISODate;
    label?: string;
    cost?: {commodity: string; qty: Dec; per: boolean};
}

/** How hledger 2's lot tracking read a posting (its `_ptype`). */
export type LotRole = "acquire" | "dispose" | "transfer-from" | "transfer-to" | "gain";

/** One lot a posting acquired, disposed of or moved. */
export interface LotFragment {
    /** The lot subaccount, `assets:broker:{2026-01-15, $50}`. */
    account: string;
    date?: ISODate;
    label?: string;
    /** The quantity this lot moved, signed as posted. */
    amount: Amount;
    /** The lot's per-unit cost basis. */
    basis?: Amount;
}

/** What lot tracking made of a posting. */
export interface PostingLot {
    role: LotRole;
    /**
     * Lot tracking GENERATED the posting (an inferred realised gain, or the
     * fee part of a lot transfer): the file does not write it, it is never
     * edited, and a save leaves it out.
     */
    generated?: true;
    lots: LotFragment[];
}

/**
 * Real, unbalanced-virtual `(a)`, or balanced-virtual `[a]` (hledger's `ptype`).
 * Virtual postings are excluded from a transaction's real balance, and only
 * real postings belong on a balance sheet — so this is NOT cosmetic: turning a
 * `[budget:env]` envelope leg into a real posting moves money that was never
 * there onto every report.
 */
export type PostingType = "regular" | "virtual" | "balancedVirtual";

/**
 * A `=` / `==` / `=*` / `==*` balance assertion: the reconciliation anchor that
 * pins an account's running balance at that point in the file. `total` is `==`
 * (this commodity ONLY); `inclusive` is `=*` (include subaccounts).
 */
export interface BalanceAssertion {
    amount: Amount;
    inclusive: boolean;
    total: boolean;
}

export interface Posting {
    account: string;
    amounts: Amount[];
    status: TxnStatus;
    comment: string;
    tags: [string, string][];
    date?: ISODate;
    /**
     * Absent means `"regular"` — the overwhelmingly common case, left off so the
     * domain object stays small (same convention as `date`).
     */
    type?: PostingType;
    /** Absent when the posting asserts nothing. */
    balanceAssertion?: BalanceAssertion;
    /**
     * Present only on a posting an `= QUERY` rule GENERATED (`hledger --auto`) —
     * never written in a file, never editable. Absent otherwise.
     */
    generated?: GeneratedBy;
    /**
     * `true` when the file writes this posting with NO amount: `amounts` is
     * what the engine's balancer inferred. An editor leaves such
     * a leg blank so a save keeps it auto-balancing. Absent otherwise — and
     * from an engine that predates the marker, which reads as "written".
     */
    elided?: true;
    /** How hledger 2's lot tracking read this posting; absent when it moves no lot. */
    lot?: PostingLot;
    /**
     * The amounts as the FILE writes them, when they may differ from
     * `amounts` (a lot posting: an inferred basis or `@`, a transfer's fee
     * split off). An editor shows and sends back these. Each `cost` is the
     * written one, never one derived from a lot. Absent elsewhere.
     */
    written?: Amount[];
}

/** The `=` auto-posting rule that generated a posting. */
export interface GeneratedBy {
    /** The rule's position in the journal's rule list (Settings › Automatic postings). */
    rule: number;
    /** Its query as written, e.g. `revenue:sales`. */
    query: string;
}

export interface Transaction {
    /** hledger tindex — stable id within a fetch. */
    index: number;
    date: ISODate;
    date2?: ISODate;
    status: TxnStatus;
    description: string;
    code: string;
    comment: string;
    tags: [string, string][];
    postings: Posting[];
    /**
     * The CSV row this entry was made from, when the journal includes the
     * data (`include bank.csv`). Such an entry is read-only: it is made again
     * on every read, so only the data or its rules file can change it.
     */
    csv?: CsvOrigin;
}

/** Where an entry made from included CSV data comes from. Files are named from the journal's folder. */
export interface CsvOrigin {
    file: string;
    /** The 1-based line the row starts on. */
    line: number;
    /** The rules file that converts it. */
    rules: string;
}

export interface PriceDirective {
    date: ISODate;
    commodity: string;
    price: Amount;
}
