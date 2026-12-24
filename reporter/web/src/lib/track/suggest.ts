// What Track's account and commodity fields suggest (`Combobox`): a short
// list, however many the books hold. Never a `<datalist>`: iOS builds a menu
// entry for every option on the app's main thread, which froze the app for a
// minute on a few thousand accounts.

import {matchAccounts} from "#ui/ui/accountMatch.js";
import {matchOptions, type ComboOption} from "#ui/ui/comboMatch.js";
import type {EntryData} from "./types.js";

const option = (name: string): ComboOption => ({value: name, label: name});

export const asOptions = (names: readonly string[]): ComboOption[] => names.map(option);

/** Account names by their parts, as Ledgeline's account fields match them (`exp:groc`). */
export const matchAccountOptions = (text: string, options: readonly ComboOption[]): ComboOption[] =>
    matchAccounts(
        text,
        options.map((o) => o.value)
    ).map((m) => option(m.name));

/** Commodities: those that start with the text before those that hold it, each in the books' order. */
export function matchCommodityOptions(text: string, options: readonly ComboOption[]): ComboOption[] {
    const query = text.trim().toLowerCase();
    const starts = (o: ComboOption): boolean => o.value.toLowerCase().startsWith(query);
    return matchOptions(text, [...options.filter(starts), ...options.filter((o) => !starts(o))]);
}

/** The commodities to offer in `journal` (every journal's for ""), the most used first. */
export function commoditiesOf(data: EntryData | null, journal: string): string[] {
    const own = (data?.commodities ?? []).filter((c) => journal === "" || c.journal === journal);
    return [...new Set(own.flatMap((c) => c.names))];
}
