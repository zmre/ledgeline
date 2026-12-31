// What the Activity chart shows: its mode, interval, commodity and category,
// and what it groups the money by.
//
// Held apart from the chart because the controls sit in the panel's header line
// on a wide window, and above the chart on a narrow one: both read this.

import type {RootCategory} from "#lib/domain/accounts.js";
import type {ChartData, ChartGroupBy, CommoditySummary, JournalSummary} from "#lib/journalView/types.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {leadOf, type Interval} from "./series";

export type CategoryScope = RootCategory | "all";

export class ChartScope {
    mode = $state<"pie" | "line">("pie");
    interval = $state<Interval>("monthly");
    chosenCommodity = $state<string | null>(null);
    /** Null follows the default, which prefers "expenses" (the most useful journal view) when present. */
    chosenGroup = $state<CategoryScope | null>(null);
    groupBy = $state<ChartGroupBy>("auto");
    /** Payees alike but for numbers and punctuation are drawn as one. */
    similar = $state(false);
    /** The engine's last answer, which ChartWidget draws. */
    drawn = $state.raw<ChartData | null>(null);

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
    /** The tags to offer: those worth grouping by, and the one picked, which a narrower search can leave with a single value. */
    readonly tags: readonly string[] = $derived.by(() => {
        const offered = this.drawn?.tags ?? [];
        const picked = this.groupBy.startsWith("tag:") ? this.groupBy.slice("tag:".length) : null;
        return picked === null || offered.includes(picked) ? offered : [...offered, picked];
    });
    /** Whether the depth, the mode and the interval have accounts to act on. */
    readonly byAccount: boolean = $derived(this.groupBy === "auto" || this.groupBy === "account");
    /** Whether the money is drawn by payee, which "auto" can come to. */
    readonly byPayee: boolean = $derived(this.groupBy === "payee" || (this.groupBy === "auto" && this.mode === "pie" && this.drawn?.bars?.by === "payee"));
}
