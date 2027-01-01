// Decoders for `/api/filter/*`, and for the `filter` block a filtered report
// carries. Strict, like every decoder here: a renamed field throws rather than
// reading as "nothing to say".

import type {
    FilterExample,
    FilterNote,
    FilterOffer,
    FilterOutcome,
    FilterPreview,
    FilterSuggestion,
    Filtered,
    FoundByStock,
    SuggestionKind,
} from "#lib/filters/types.js";
import {SUGGESTION_KINDS} from "#lib/filters/types.js";
import {ApiShapeError} from "./client";
import {arr, bool, num, obj, str, strings} from "./journalViewDecode";

const nullable = <T>(raw: unknown, decode: (raw: unknown) => T): T | null => (raw === null || raw === undefined ? null : decode(raw));

function decodeNote(raw: unknown, context: string): FilterNote {
    const note = obj(raw, context);
    return Object.freeze({kind: str(note.kind, `${context}.kind`), message: str(note.message, `${context}.message`)});
}

function decodeOutcome(raw: unknown): FilterOutcome {
    const context = "filter";
    const outcome = obj(raw, context);
    return Object.freeze({
        query: str(outcome.query, `${context}.query`),
        applied: bool(outcome.applied, `${context}.applied`),
        transactions: num(outcome.transactions, `${context}.transactions`),
        postings: num(outcome.postings, `${context}.postings`),
        goals: nullable(outcome.goals, (goals) => strings(goals, `${context}.goals`)),
        notes: Object.freeze(arr(outcome.notes, `${context}.notes`).map((note, i) => decodeNote(note, `${context}.notes[${i}]`))),
    });
}

/**
 * `report` with what the request's filter did to it, and the main money it was
 * shown in when the request asked for that. An answer with neither is `report`
 * itself.
 */
export function withFilter<T extends object>(raw: unknown, report: T): Filtered<T> {
    const {filter, mainMoney} = typeof raw === "object" && raw !== null ? (raw as {filter?: unknown; mainMoney?: unknown}) : {};
    if (filter === undefined && mainMoney === undefined) return report;
    return Object.freeze({
        ...report,
        ...(filter === undefined ? {} : {filter: decodeOutcome(filter)}),
        ...(mainMoney === undefined ? {} : {mainMoney: nullable(mainMoney, (money) => str(money, "report.mainMoney"))}),
    });
}

function decodeFound(raw: unknown): FoundByStock {
    const context = "filter preview.found";
    const found = obj(raw, context);
    return Object.freeze({
        stocks: strings(found.stocks, `${context}.stocks`),
        accounts: bool(found.accounts, `${context}.accounts`),
        spelledOut: nullable(found.spelledOut, (text) => str(text, `${context}.spelledOut`)),
    });
}

/** `GET /api/filter/preview`. */
export function decodeFilterPreview(raw: unknown): FilterPreview {
    const preview = obj(raw, "filter preview");
    return Object.freeze({
        transactions: nullable(preview.transactions, (count) => num(count, "filter preview.transactions")),
        totalTransactions: num(preview.totalTransactions, "filter preview.totalTransactions"),
        error: nullable(preview.error, (error) => str(error, "filter preview.error")),
        found: nullable(preview.found, decodeFound),
    });
}

const isKind = (kind: string): kind is SuggestionKind => (SUGGESTION_KINDS as readonly string[]).includes(kind);

function decodeSuggestion(raw: unknown, context: string): FilterSuggestion {
    const suggestion = obj(raw, context);
    const kind = str(suggestion.kind, `${context}.kind`);
    if (!isKind(kind)) throw new ApiShapeError(`${context}: unknown kind ${JSON.stringify(kind)}`);
    return Object.freeze({
        kind,
        label: str(suggestion.label, `${context}.label`),
        count: nullable(suggestion.count, (count) => num(count, `${context}.count`)),
        before: str(suggestion.before, `${context}.before`),
        after: str(suggestion.after, `${context}.after`),
        spellings: suggestion.spellings === undefined ? [] : decodeSuggestionList(suggestion.spellings, `${context}.spellings`),
    });
}

const decodeSuggestionList = (raw: unknown, context: string): readonly FilterSuggestion[] =>
    Object.freeze(arr(raw, context).map((suggestion, i) => decodeSuggestion(suggestion, `${context}[${i}]`)));

/** `GET /api/filter/suggest`. */
export const decodeFilterSuggestions = (raw: unknown): readonly FilterSuggestion[] =>
    decodeSuggestionList(obj(raw, "filter suggestions").suggestions, "filter suggestions");

/** `GET /api/filter/instead`. */
export function decodeFilterOffers(raw: unknown): readonly FilterOffer[] {
    return Object.freeze(
        arr(obj(raw, "filter offers").offers, "filter offers").map((entry, i) => {
            const context = `filter offers[${i}]`;
            const offer = obj(entry, context);
            return Object.freeze({
                reason: nullable(offer.reason, (reason) => str(reason, `${context}.reason`)),
                label: str(offer.label, `${context}.label`),
                text: str(offer.text, `${context}.text`),
                transactions: num(offer.transactions, `${context}.transactions`),
            });
        })
    );
}

/** `GET /api/filter/narrow`: the search's new text. */
export const decodeNarrowed = (raw: unknown): string => str(obj(raw, "narrowed filter").text, "narrowed filter.text");

/** `GET /api/filter/examples`. */
export function decodeFilterExamples(raw: unknown): readonly FilterExample[] {
    return Object.freeze(
        arr(obj(raw, "filter examples").examples, "filter examples").map((entry, i) => {
            const context = `filter examples[${i}]`;
            const example = obj(entry, context);
            return Object.freeze({text: str(example.text, `${context}.text`), means: str(example.means, `${context}.means`)});
        })
    );
}
