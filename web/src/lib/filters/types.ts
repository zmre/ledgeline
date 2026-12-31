// What the engine says about a filter: what it did to a report, how much it
// picks, and what could be written in its field. The filter itself is text,
// and only the engine reads it.

/**
 * Which field is being written in: bare words mean accounts on the reports, and any text in the Journal.
 * Holdings has the reports' field, but there a bare word also finds a stock by its symbol or its name.
 */
export type FilterPlace = "reports" | "holdings" | "journal";

/** Something a filtered page has to say about its figures. */
export interface FilterNote {
    /** `single-transactions`, `tagged-entries`, `as-recorded`, `no-goals`, `no-holdings`. A kind this page doesn't know still has its sentence. */
    readonly kind: string;
    readonly message: string;
}

/** What a filter did to one report. */
export interface FilterOutcome {
    /** The filter as typed. */
    readonly query: string;
    /** False when the report can't follow the filter, and so has no figures. */
    readonly applied: boolean;
    /** Transactions with a posting the filter picks. */
    readonly transactions: number;
    readonly postings: number;
    /** The accounts whose goals are counted (the budget only), else null. */
    readonly goals: readonly string[] | null;
    readonly notes: readonly FilterNote[];
}

/**
 * An answer to a report request: what it always was, and what the engine did
 * with what the request left to it. `filter` is absent without a filter;
 * `mainMoney` is there only when the report was asked for in the books' main
 * money, and is null when that left it as recorded.
 */
export type Filtered<T> = T & {readonly filter?: FilterOutcome; readonly mainMoney?: string | null};

/** What a filter's bare words found by stock, on Holdings. */
export interface FoundByStock {
    /** Each stock, by name and symbol. */
    readonly stocks: readonly string[];
    /** The same words are in an account's name too. */
    readonly accounts: boolean;
    /** The same filter for a page where a bare word is only an account; null when it can't be written. */
    readonly spelledOut: string | null;
}

/** How much a filter picks, or why it can't be read. */
export interface FilterPreview {
    /** Null with an `error`. */
    readonly transactions: number | null;
    readonly totalTransactions: number;
    /** Why it can't be used, in a sentence. */
    readonly error: string | null;
    /** Null unless a bare word found a stock, which only one on Holdings can. */
    readonly found: FoundByStock | null;
}

export const SUGGESTION_KINDS = ["accounts", "account", "payee", "tag", "type", "commodity", "holding", "status", "text"] as const;
export type SuggestionKind = (typeof SUGGESTION_KINDS)[number];

/** One thing the word at the cursor could be. */
export interface FilterSuggestion {
    readonly kind: SuggestionKind;
    readonly label: string;
    /** Transactions, or for `accounts` the accounts; null when not counted. */
    readonly count: number | null;
    /** The field's text once chosen, up to the cursor and after it. */
    readonly before: string;
    readonly after: string;
    /** A payee's spellings, each to be picked alone. */
    readonly spellings: readonly FilterSuggestion[];
}

/** Another filter to use, where the typed one finds nothing or can't be read. */
export interface FilterOffer {
    /** What is wrong with the typed one, where there is something to say. */
    readonly reason: string | null;
    readonly label: string;
    readonly text: string;
    readonly transactions: number;
}

/** A filter over a name these books have, for the syntax help. */
export interface FilterExample {
    readonly text: string;
    readonly means: string;
}
