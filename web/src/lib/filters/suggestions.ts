// The rows of the list under a filter field: suggestions with the opened
// payee's spellings under it, or the examples of the syntax help.
// Pure; `QueryField.svelte` draws them and owns the keyboard.

import type {FilterExample, FilterSuggestion, SuggestionKind} from "./types";

const KIND_NAMES: Record<SuggestionKind, string> = {
    accounts: "Accounts",
    account: "Account",
    payee: "Payee",
    tag: "Tag",
    type: "Type",
    commodity: "Currency",
    holding: "Holding",
    status: "Status",
    text: "Text",
};

export interface FieldRow {
    readonly key: string;
    /** The word in front of the row; "" when the row above already says it. */
    readonly kind: string;
    readonly label: string;
    /** The count, in words; "" when there is none. */
    readonly count: string;
    /** A quiet second text: what an example means. */
    readonly detail: string;
    /** How many spellings the row stands for, when it opens to show them. */
    readonly spellings: number;
    readonly open: boolean;
    /** One of the spellings under an opened row. */
    readonly nested: boolean;
    /** The field's text once chosen, up to the cursor and after it. */
    readonly before: string;
    readonly after: string;
}

/** "1,204 transactions", "1 transaction". */
export const counted = (n: number, noun: string): string => `${n.toLocaleString("en-US")} ${noun}${n === 1 ? "" : "s"}`;

function suggestionRow(suggestion: FilterSuggestion, key: string, nested: boolean, open: boolean): FieldRow {
    return {
        key,
        kind: nested ? "" : KIND_NAMES[suggestion.kind],
        label: suggestion.label,
        count: suggestion.count === null ? "" : counted(suggestion.count, suggestion.kind === "accounts" ? "account" : "transaction"),
        detail: "",
        spellings: suggestion.spellings.length,
        open,
        nested,
        before: suggestion.before,
        after: suggestion.after,
    };
}

/** `suggestions` as rows, the spellings of the one keyed `opened` listed under it. */
export function suggestionRows(suggestions: readonly FilterSuggestion[], opened: string | null): FieldRow[] {
    return suggestions.flatMap((suggestion, at) => {
        const key = `${at}`;
        const row = suggestionRow(suggestion, key, false, key === opened);
        const spellings = row.open ? suggestion.spellings.map((spelling, i) => suggestionRow(spelling, `${key}.${i}`, true, false)) : [];
        const repeated = at > 0 && suggestions[at - 1].kind === suggestion.kind && suggestion.kind !== "accounts";
        return [repeated ? {...row, kind: ""} : row, ...spellings];
    });
}

/** The syntax help's rows: each example added to what the field holds. */
export function exampleRows(examples: readonly FilterExample[], text: string): FieldRow[] {
    const held = text.trim();
    return examples.map(({text: example, means}, at) => ({
        key: `${at}`,
        kind: "",
        label: example,
        count: "",
        detail: means,
        spellings: 0,
        open: false,
        nested: false,
        before: `${held === "" ? "" : `${held} `}${example} `,
        after: "",
    }));
}
