<!-- The Activity chart by payee or by tag: a bar each, longest first, then the
     rest as one, which opens to the full list. One colour, since the names say
     which is which; what has no name of its own is gray. A bar below zero, a
     payee that gave back more than it took, goes left of a zero line, and then
     nobody has a share of the total to state.
     Every bar is a button: it adds its payee or tag to the journal's search. -->
<script lang="ts">
    import {chartColors} from "#lib/format/chartColors.svelte.js";
    import type {ChartBar, ChartBars, ChartFigure} from "#lib/journalView/types.js";
    import {barName, barScale, otherName, partOf} from "./chartBars";

    let {bars, onPick}: {bars: ChartBars; onPick: (bar: ChartBar) => void} = $props();

    let open = $state(false);
    const other = $derived(open ? null : bars.other);
    const rows = $derived(open ? [...bars.rows, ...bars.rest] : bars.rows);
    const scale = $derived(barScale([...rows, ...(other === null ? [] : [other])].map((bar) => bar.value)));
    const part = $derived(partOf(bars));

    const ROW =
        "col-span-full grid min-h-8 cursor-pointer grid-cols-subgrid items-center rounded px-1 text-left text-xs hover:bg-base-300/60 focus-visible:bg-primary/25 focus-visible:outline-none md:min-h-0 md:py-0.5";
    const count = (n: number): string => (n === 1 ? "1 transaction" : `${n} transactions`);
</script>

{#snippet cells(name: string, figure: ChartFigure, color: string, muted: boolean)}
    {@const {left, width} = scale.span(figure.value)}
    {@const share = part(figure.value)}
    <span class={["truncate", muted && "text-muted"]}>{name}</span>
    <span class="relative h-3 self-center" aria-hidden="true">
        {#if scale.zero > 0}<span class="absolute -inset-y-1.5 border-l border-base-content/30" style="left:{scale.zero}%"></span>{/if}
        <span
            class={["absolute inset-y-0 min-w-0.5", figure.value < 0 ? "rounded-l" : "rounded-r"]}
            data-testid="insights-bar"
            style="left:{left}%;width:{width}%;background:{color}"
        ></span>
    </span>
    <span class="text-right tabular-nums">{figure.formatted}</span>
    <span class="text-right text-muted tabular-nums">{share ?? ""}</span>
{/snippet}

<div
    class={[
        "grid w-full max-w-4xl grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto_auto] content-start gap-x-3 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_auto_auto]",
        open && "max-h-80 overflow-y-auto md:max-h-(--ll-insights-body)",
    ]}
    data-testid="insights-bars"
>
    {#each rows as bar (bar.name)}
        {@const name = barName(bar.name, bars.by)}
        <button type="button" class={ROW} title="{name}: {count(bar.transactions)}. Click to add it to the search." onclick={() => onPick(bar)}>
            {@render cells(name, bar, bar.name === null ? chartColors.other : chartColors.colorAt(0), bar.name === null)}
        </button>
    {/each}
    <!-- One button both ways, so it keeps the focus. -->
    {#if bars.other !== null}
        <button type="button" class={[ROW, open && "sticky bottom-0 bg-base-200"]} aria-expanded={open} onclick={() => (open = !open)}>
            {#if other !== null}
                {@render cells(otherName(other.count, bars.by), other, chartColors.other, true)}
            {:else}
                <span class="text-muted">Show fewer</span>
            {/if}
        </button>
    {/if}
</div>
