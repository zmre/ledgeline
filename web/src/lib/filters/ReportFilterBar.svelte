<!-- The one filter of the Reports tabs, Holdings and Budget: a field, and beside
     it a line that says what the figures below are for. The root layout draws
     it above those pages, so it stays where it is while you move between them.

     While something is filtered the bar sticks under the header, so a page
     scrolled to its foot still says so, and never folds. Empty on a phone it
     folds to nothing: the header (or the iOS app's menu) has a button that
     opens it, and so does `/`. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import FilterOffers from "./FilterOffers.svelte";
    import QueryField from "./QueryField.svelte";
    import {counted, foundByStock} from "./suggestions";
    import type {FilterPlace} from "./types";

    let {
        height = $bindable(0),
        place = "reports",
    }: {
        /** How much of the window's top it covers while it sticks; 0 when it doesn't. */
        height?: number;
        /** The page below, where what is typed can mean something else. */
        place?: Exclude<FilterPlace, "journal">;
    } = $props();

    const uid = $props.id();
    const statusId = `report-filter-status-${uid}`;

    let field = $state<ReturnType<typeof QueryField> | null>(null);
    let unfolded = $state(false);
    let tall = $state(0);

    const on = $derived(reportFilter.applied !== "");
    const problem = $derived(reportFilter.problem);
    const folds = $derived(reportFilter.text === "" && !on && !unfolded);
    const nothing = $derived(on && reportFilter.picked?.transactions === 0);
    /** Stocks a bare word found, on Holdings: elsewhere it would be an account. */
    const found = $derived(nothing ? null : (reportFilter.picked?.found ?? null));
    /** Not when it finds nothing: there is little to scroll, and what to use instead takes room. */
    const sticks = $derived(on && !nothing);

    $effect(() => {
        height = sticks ? tall : 0;
        return () => (height = 0);
    });

    function apply(text: string): void {
        // Left empty, it folds again.
        if (text.trim() === "") unfolded = false;
        void reportFilter.apply(text);
    }

    function clear(): void {
        unfolded = false;
        reportFilter.clear();
    }

    /** Open the field and put the cursor in it, what it says selected. */
    export function focus(): void {
        field?.focus();
    }

    registerKeys(
        untrack(() => ({
            id: "report-filter-clear",
            priority: PRIORITY.widget,
            bindings: [
                {
                    keys: "\\",
                    label: "Clear the filter",
                    group: "Filters",
                    enabled: () => on || reportFilter.text !== "",
                    run: clear,
                },
            ],
        }))
    );
</script>

<div
    class={[
        "-mx-4 -mt-4 mb-1 border-b px-4 pt-3 pb-2",
        sticks ? "sticky top-(--ll-chrome-top) z-20 border-base-300 bg-base-100" : "border-transparent",
        folds && "hidden sm:block",
    ]}
    bind:clientHeight={tall}
    data-testid="report-filter"
>
    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
        <div class="w-full sm:w-md">
            <QueryField
                bind:this={field}
                value={reportFilter.text}
                {place}
                label="Filter reports"
                placeholder={place === "holdings" ? "Filter: account, stock, tag…" : "Filter: account, payee, tag…"}
                clearLabel="Clear filter"
                keyId="report-filter-field"
                active={on}
                problem={problem !== null}
                describedBy={statusId}
                testid="report-filter-field"
                onReveal={() => (unfolded = true)}
                onInput={(text) => reportFilter.write(text)}
                onApply={apply}
            />
        </div>
        <div id={statusId} role="status" class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm" data-testid="report-filter-status">
            {#if problem !== null}
                <!-- The engine quotes what was typed in backticks. -->
                <span>
                    {#each problem.split("`") as part, at (at)}{#if at % 2 === 1}<code>{part}</code>{:else}{part}{/if}{/each}
                </span>
                <span class="text-muted">
                    {#if on}Still showing <code class="[overflow-wrap:anywhere]">{reportFilter.applied}</code>.{:else}Still showing everything.{/if}
                </span>
            {:else if on}
                <span>
                    {#if nothing}
                        Nothing in these books matches <code class="[overflow-wrap:anywhere]">{reportFilter.applied}</code>
                    {:else}
                        Filtered by <code class="font-semibold [overflow-wrap:anywhere]">{reportFilter.applied}</code>
                    {/if}
                </span>
                {#if found !== null}
                    <span class="text-muted" title={found.stocks.join("\n")} data-testid="report-filter-found">{foundByStock(found)}</span>
                {/if}
                {#if reportFilter.picked !== null && !nothing}
                    <span class="text-muted tabular-nums">
                        {(reportFilter.picked.transactions ?? 0).toLocaleString("en-US")} of {counted(reportFilter.picked.totalTransactions, "transaction")}
                    </span>
                {/if}
                <button type="button" class="btn gap-1 btn-ghost btn-xs" onclick={clear}>
                    Clear <kbd class="kbd hidden kbd-xs sm:inline-flex" aria-hidden="true">\</kbd>
                </button>
            {/if}
        </div>
    </div>
    {#if problem !== null || nothing}
        <div class="mt-2 text-sm">
            <FilterOffers text={problem === null ? reportFilter.applied : reportFilter.text} {place} onUse={(text) => void reportFilter.apply(text)} />
        </div>
    {/if}
</div>
