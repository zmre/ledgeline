<!-- What a converted view could not convert, and what it converted through a
     purchase price: the two notices the reports page shows under its
     controls, for the views that carry their own Commodities control (Budget,
     Insights, Subscriptions, Projections). Nothing renders when the view's
     `meta` names neither, which is every view read as recorded but Insights,
     whose net worth is always valued. -->
<script lang="ts">
    import {commodityName} from "#lib/format/amounts.js";
    import type {ReportMeta} from "#lib/reports/types.js";

    let {meta}: {meta: ReportMeta | null | undefined} = $props();

    const unpriced = $derived(meta?.unpriced ?? []);
    const fromCosts = $derived(meta?.fromCosts ?? []);
</script>

{#if unpriced.length > 0}
    <div class="alert rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="unpriced-warning">
        <span>Some amounts are not converted — no price for: {unpriced.map(commodityName).join(", ")}</span>
    </div>
{/if}
{#if fromCosts.length > 0}
    <div class="alert rounded-box px-3 py-2 text-sm alert-info" role="status" data-testid="from-costs-notice">
        <span>
            Some amounts are valued from a purchase price — no market price for:
            {fromCosts.map((entry) => `${commodityName(entry.commodity)} in ${commodityName(entry.target)}, paid ${entry.date}`).join("; ")}
        </span>
    </div>
{/if}
