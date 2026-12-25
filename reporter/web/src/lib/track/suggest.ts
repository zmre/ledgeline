// What Track's commodity fields suggest (`Combobox`).

import {matchOptions, type ComboOption} from "#ui/ui/comboMatch.js";
import type {EntryData} from "./types.js";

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
