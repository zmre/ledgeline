<!-- The Activity chart's controls: what it groups by, pie or line, the line's
     interval, and the commodity and category when there is a choice. No wrapper:
     they flow in whatever row the panel puts them in.
     Payees and tags are only ever bars, so with one picked there is no mode. -->
<script lang="ts">
    import type {RootCategory} from "#lib/domain/accounts.js";
    import type {ChartGroupBy} from "#lib/journalView/types.js";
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

<select
    class="select w-26 select-xs"
    value={scope.groupBy}
    onchange={(e) => (scope.groupBy = e.currentTarget.value as ChartGroupBy)}
    aria-label="Group by"
    title="Group by. Auto is by account, or by payee when the search leaves one account."
>
    <option value="auto">Group: auto</option>
    <option value="account">By account</option>
    <option value="payee">By payee</option>
    {#each scope.tags as tag (tag)}
        <option value="tag:{tag}">By {tag}</option>
    {/each}
</select>
{#if scope.byAccount}
    <div class="join" role="group" aria-label="Chart mode">
        <button
            type="button"
            class="btn join-item btn-xs {scope.mode === 'pie' ? 'btn-active' : ''}"
            aria-pressed={scope.mode === "pie"}
            onclick={() => (scope.mode = "pie")}
        >
            {scope.byPayee ? "Bars" : "Pie"}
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
{/if}
{#if scope.byAccount && scope.mode === "line"}
    <select class="select w-22 select-xs" bind:value={scope.interval} aria-label="Interval">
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
{#if scope.byPayee}
    <label
        class="flex cursor-pointer items-center gap-1.5 text-xs whitespace-nowrap"
        title="Count payees as one when only numbers and punctuation tell them apart"
    >
        <input type="checkbox" class="checkbox checkbox-xs" bind:checked={scope.similar} />
        Combine similar names
    </label>
{/if}
