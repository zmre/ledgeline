<script lang="ts">
    // The check numbers and memos a statement has and its rules file leaves
    // out. A rules file that never mentions a column is not an error, so
    // nothing else on the page would say it.
    //
    // Quiet when everything is used: the ordinary import has nothing to read.
    import {missingWords, unusedHeadline} from "../bookArrival";
    import type {Arrival} from "../importTypes";

    let {
        arrival,
        saved,
    }: {
        arrival: Arrival | null;
        /** The import has been made. */
        saved: boolean;
    } = $props();

    const headline = $derived(arrival === null ? null : unusedHeadline(arrival, saved));
</script>

{#if arrival !== null && headline !== null}
    <div class="alert flex flex-col items-start gap-1 rounded-box py-2 text-sm alert-warning" role="status" data-testid="imports-unused">
        <span>{headline}</span>
        {#if !saved}
            <span class="text-xs">To keep them, name their columns in the Edit Rules tab: a check number goes in "code" and a memo in "comment".</span>
        {/if}
        <details class="w-full text-xs">
            <summary class="cursor-pointer">Show them</summary>
            <ul class="mt-1 max-h-48 overflow-auto">
                {#each arrival.missing as item, i (i)}
                    <li class="[overflow-wrap:anywhere]">
                        Line {item.line}. {missingWords(item)}. {[item.date, item.payee].filter((part) => part !== "").join(", ")}
                    </li>
                {/each}
            </ul>
            {#if arrival.missingTotal > arrival.missing.length}<p>And {arrival.missingTotal - arrival.missing.length} more.</p>{/if}
        </details>
    </div>
{/if}
