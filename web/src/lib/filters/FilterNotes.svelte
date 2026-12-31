<!-- What a filter has to say about the page it is on: a line for each thing
     that reads differently, or, where the page can't follow the filter at all,
     why there are no figures and the way back to them. The page draws nothing
     else then. Draws nothing without a filter. -->
<script lang="ts">
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import type {FilterOutcome} from "./types";

    let {filter}: {filter: FilterOutcome | undefined} = $props();
</script>

{#if filter?.applied === false}
    <div class="card bg-base-200" data-testid="filter-not-applied">
        <div class="card-body items-center py-16 text-center">
            <h2 class="card-title">No figures for this filter</h2>
            {#each filter.notes as note (note.kind)}<p class="max-w-prose text-muted">{note.message}</p>{/each}
            <button type="button" class="btn mt-2 btn-primary btn-sm" onclick={() => reportFilter.clear()}>Clear the filter</button>
        </div>
    </div>
{:else if filter !== undefined}
    {#each filter.notes as note (note.kind)}
        <p class="text-sm text-muted" data-testid="filter-note">{note.message}</p>
    {/each}
{/if}
