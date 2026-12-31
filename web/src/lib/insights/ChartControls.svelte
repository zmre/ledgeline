<!-- The Activity chart's controls: pie or line, the line's interval, and the
     commodity and category when there is a choice. No wrapper: they flow in
     whatever row the panel puts them in. -->
<script lang="ts">
    import type {RootCategory} from "#lib/domain/accounts.js";
    import type {CategoryScope, ChartScope} from "./chartScope.svelte.js";

    let {scope}: {scope: ChartScope} = $props();

    // Human labels for the category scope selector (root account groups).
    const GROUP_LABELS: Record<RootCategory, string> = {
        expense: "Expenses",
        revenue: "Income",
        asset: "Assets",
        liability: "Liabilities",
        equity: "Equity",
        other: "Other",
    };
</script>

<div class="join" role="group" aria-label="Chart mode">
    <button
        type="button"
        class="btn join-item btn-xs {scope.mode === 'pie' ? 'btn-active' : ''}"
        aria-pressed={scope.mode === "pie"}
        onclick={() => (scope.mode = "pie")}
    >
        Pie
    </button>
    <button
        type="button"
        class="btn join-item btn-xs {scope.mode === 'line' ? 'btn-active' : ''}"
        aria-pressed={scope.mode === "line"}
        onclick={() => (scope.mode = "line")}
    >
        Line
    </button>
</div>
{#if scope.mode === "line"}
    <select class="select w-24 select-xs" bind:value={scope.interval} aria-label="Interval">
        <option value="daily">Daily</option>
        <option value="weekly">Weekly</option>
        <option value="monthly">Monthly</option>
    </select>
{/if}
{#if scope.commodities.length > 1}
    <select class="select w-20 select-xs" value={scope.commodity} onchange={(e) => (scope.chosenCommodity = e.currentTarget.value)} aria-label="Commodity">
        {#each scope.commodities as c (c)}
            <option value={c}>{c}</option>
        {/each}
    </select>
{/if}
{#if scope.groups.length > 1}
    <select
        class="select w-32 select-xs"
        value={scope.group}
        onchange={(e) => (scope.chosenGroup = e.currentTarget.value as CategoryScope)}
        aria-label="Category"
    >
        <option value="all">All categories</option>
        {#each scope.groups as g (g)}
            <option value={g}>{GROUP_LABELS[g]}</option>
        {/each}
    </select>
{/if}
