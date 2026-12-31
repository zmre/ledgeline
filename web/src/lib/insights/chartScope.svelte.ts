// What the Activity chart shows: its mode, interval, commodity and category.
//
// Held apart from the chart because the controls sit in the panel's header line
// on a wide window, and above the chart on a narrow one: both read this.

import type {RootCategory} from "#lib/domain/accounts.js";
import type {CommoditySummary, JournalSummary} from "#lib/journalView/types.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {leadOf, type Interval} from "./series";

export type CategoryScope = RootCategory | "all";

export class ChartScope {
    mode = $state<"pie" | "line">("pie");
    interval = $state<Interval>("monthly");
    chosenCommodity = $state<string | null>(null);
    /** Null follows the default, which prefers "expenses" (the most useful journal view) when present. */
    chosenGroup = $state<CategoryScope | null>(null);

    readonly #summary: () => JournalSummary | null;

    constructor(summary: () => JournalSummary | null) {
        this.#summary = summary;
    }

    readonly commodities: readonly string[] = $derived.by(() => this.#summary()?.commodities ?? []);
    /** The one on the chart: the pick while the view still holds it, else the lead. */
    readonly commodity: string = $derived.by(() =>
        this.chosenCommodity !== null && this.commodities.includes(this.chosenCommodity)
            ? this.chosenCommodity
            : (leadOf(this.#summary())?.commodity ?? journal.dominantCommodity)
    );
    readonly entry: CommoditySummary | null = $derived.by(
        () => this.#summary()?.perCommodity.find((candidate) => candidate.commodity === this.commodity) ?? null
    );
    readonly groups: readonly RootCategory[] = $derived.by(() => this.entry?.categories ?? []);
    /** The pick while it is still there, else expenses when present, else everything. */
    readonly group: CategoryScope = $derived.by(() => {
        if (this.chosenGroup !== null && (this.chosenGroup === "all" || this.groups.includes(this.chosenGroup))) return this.chosenGroup;
        return this.groups.includes("expense") ? "expense" : "all";
    });
}
