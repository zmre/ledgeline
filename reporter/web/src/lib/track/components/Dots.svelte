<!-- The last seven days, oldest first: a filled dot for a done day, a ring
     for a day with an entry that isn't done, a dash for a rest day, a faint
     dot for nothing. Each says its day and value in its tooltip and label. -->
<script lang="ts">
    import {dotLabel} from "../format.js";
    import type {DayDot} from "../types.js";

    let {days, unit}: {days: DayDot[]; unit: string | null} = $props();
</script>

<ol class="flex items-center gap-1.5" aria-label="Last 7 days" data-testid="tracker-dots">
    {#each days as day (day.date)}
        {@const label = dotLabel(day, unit)}
        <li title={label} aria-label={label} data-done={day.done} class="flex size-3 items-center justify-center">
            {#if day.done}
                <span class="size-3 rounded-full bg-success"></span>
            {:else if day.rest}
                <span class="h-0.5 w-3 rounded bg-base-content/30"></span>
            {:else if day.value !== null}
                <span class="size-3 rounded-full border-2 border-primary"></span>
            {:else}
                <span class="size-2 rounded-full bg-base-content/15"></span>
            {/if}
        </li>
    {/each}
</ol>
