<!-- The panel's three figures as a narrow statement beside the chart, on a wide
     window: label on the left, amount on the right, a rule over the last one
     because it is the other two added up (Net, Net cash).

     The column is as wide as its largest amount, up to 20rem; one longer than
     that wraps inside the column rather than running into the chart. The other
     commodities sit under their figure and never widen it (`w-0 min-w-full`). -->
<script lang="ts" module>
    export interface Figure {
        label: string;
        value: string;
        valueClass: string;
        /** The same figure in other commodities. */
        extras?: readonly string[];
        testid?: string;
    }
</script>

<script lang="ts">
    let {figures, testid}: {figures: readonly Figure[]; testid?: string} = $props();
</script>

<dl class="flex w-fit max-w-80 min-w-48 shrink-0 flex-col justify-center gap-y-1.5 border-r border-base-content/10 pr-6" data-testid={testid}>
    {#each figures as figure, i (figure.label)}
        <div
            class={["flex flex-wrap items-baseline justify-between gap-x-4", i === figures.length - 1 && "border-t border-base-content/15 pt-1.5"]}
            data-testid={figure.testid}
        >
            <dt class="text-xs text-muted">{figure.label}</dt>
            <dd class={["min-w-0 text-right text-xl leading-7 font-bold [overflow-wrap:anywhere] tabular-nums", figure.valueClass]} data-figure>
                {figure.value}
            </dd>
            {#if figure.extras !== undefined && figure.extras.length > 0}
                <dd class="flex w-0 min-w-full flex-wrap justify-end gap-x-2 text-xs text-muted tabular-nums">
                    {#each figure.extras as extra (extra)}<span class="[overflow-wrap:anywhere]">{extra}</span>{/each}
                </dd>
            {/if}
        </div>
    {/each}
</dl>
