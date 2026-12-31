<!-- Big numbers: Income / Expenses / Net for the filtered period.
     The lead commodity (most income and expenses, then most used) prominent;
     other commodities listed small.
     Every figure is the engine's exact Dec (`/api/journal/summary`, sign-adjusted
     per the journal's detected conventions), formatted with formatAmount — no
     float accumulation anywhere.
     A row of tiles, or (`column`) the narrow statement beside the chart. -->
<script lang="ts">
    import {formatAmount, type Dec} from "#lib/domain/money.js";
    import {DEFAULT_AMOUNT_STYLE, shownSign, ZERO} from "#lib/format/amounts.js";
    import {signClass} from "#lib/format/sign.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import type {CommoditySummary, JournalSummary} from "#lib/journalView/types.js";
    import FigureColumn, {type Figure} from "./FigureColumn.svelte";
    import {leadOf} from "./series";

    let {summary, column = false}: {summary: JournalSummary | null; column?: boolean} = $props();

    /**
     * An empty view reads as zeros in the journal's own commodity: dollars for
     * an empty journal, but no `$` on a book written in bare numbers (`0.00`).
     * One still loading reads as "…": a zero would be a figure nobody computed.
     */
    const empty = $derived<CommoditySummary>({
        commodity: journal.dominantCommodity,
        style: DEFAULT_AMOUNT_STYLE,
        income: ZERO,
        expenses: ZERO,
        net: ZERO,
        categories: [],
    });

    const lead = $derived(leadOf(summary));
    const primary = $derived(lead ?? empty);
    const others = $derived(summary?.perCommodity.filter((entry) => entry !== lead) ?? []);

    const fmt = (entry: CommoditySummary, qty: Dec): string => (summary === null ? "…" : formatAmount({commodity: entry.commodity, qty, style: entry.style}));

    interface Stat extends Figure {
        extras: string[];
    }

    const stats: Stat[] = $derived.by(() => {
        const extras = (pick: (entry: CommoditySummary) => Dec): string[] =>
            others.filter((entry) => pick(entry).m !== 0n).map((entry) => fmt(entry, pick(entry)));
        return [
            {label: "Income", value: fmt(primary, primary.income), valueClass: "", extras: extras((n) => n.income)},
            {label: "Expenses", value: fmt(primary, primary.expenses), valueClass: "", extras: extras((n) => n.expenses)},
            {label: "Net", value: fmt(primary, primary.net), valueClass: signClass(shownSign(primary.net, primary.style)), extras: extras((n) => n.net)},
        ];
    });
</script>

{#if column}
    <FigureColumn figures={stats} />
{:else}
    <div class="stats w-full stats-vertical bg-base-200 shadow-none sm:stats-horizontal">
        {#each stats as stat (stat.label)}
            <div class="stat px-4 py-3">
                <div class="stat-title text-xs">{stat.label}</div>
                <div class="stat-value text-2xl md:text-3xl {stat.valueClass}">{stat.value}</div>
                {#if stat.extras.length > 0}
                    <div class="stat-desc">{stat.extras.join(" · ")}</div>
                {/if}
            </div>
        {/each}
    </div>
{/if}
