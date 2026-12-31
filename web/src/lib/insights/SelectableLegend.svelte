<!-- The Activity chart's legend: its own box, so it never overlaps the plot. As
     many columns as fit, or (`column`) one beside the chart. Each entry is
     a button, as in layerchart's built-in legend: click it to show that account
     alone (again to bring the rest back, another to add it), hover to pick it
     out. A long name gives up its parents before its leaf, which is what tells
     accounts apart. -->
<script lang="ts" module>
    export interface SelectableEntry {
        key: string;
        color: string;
        /** The figure behind the entry, already formatted. Shown from `sm`: a phone has the room for names only. */
        amount?: string;
    }
</script>

<script lang="ts">
    import AccountLabel from "#lib/components/AccountLabel.svelte";

    let {
        entries,
        selected,
        swatch = "dot",
        column = "",
        onToggle,
        onHighlight,
    }: {
        entries: readonly SelectableEntry[];
        /** The keys shown alone; empty shows everything. */
        selected: readonly string[];
        swatch?: "dot" | "line";
        /** The utility that makes it one column, at the width where it moves beside the chart. */
        column?: string;
        onToggle: (key: string) => void;
        /** The entry under the pointer or holding focus, or null. */
        onHighlight: (key: string | null) => void;
    } = $props();

    /** Each name's room in px, by entry. It comes from the grid, never from the name: shortening one would shrink its room again. */
    let room = $state<Record<string, number>>({});
</script>

<ul class={["grid grid-cols-[repeat(auto-fill,minmax(min(10rem,100%),1fr))] gap-x-2", column]} data-testid="insights-legend">
    {#each entries as entry (entry.key)}
        <li class="min-w-0">
            <button
                type="button"
                class={[
                    "flex w-full min-w-0 cursor-pointer items-center gap-2 rounded px-1 py-0.5 text-left text-xs hover:bg-base-300/60 focus-visible:bg-primary/25 focus-visible:outline-none",
                    selected.length > 0 && !selected.includes(entry.key) && "opacity-40",
                ]}
                aria-pressed={selected.includes(entry.key)}
                title={entry.key}
                onclick={() => onToggle(entry.key)}
                onpointerenter={() => onHighlight(entry.key)}
                onpointerleave={() => onHighlight(null)}
                onfocus={() => onHighlight(entry.key)}
                onblur={() => onHighlight(null)}
            >
                {#if swatch === "line"}
                    <span class="w-4 shrink-0 border-t-2" style="border-color:{entry.color}"></span>
                {:else}
                    <span class="h-2.5 w-2.5 shrink-0 rounded-full" style="background:{entry.color}"></span>
                {/if}
                <span class="flex min-w-0 flex-1" bind:clientWidth={room[entry.key]}>
                    <AccountLabel name={entry.key} maxWidth={room[entry.key] > 0 ? room[entry.key] : undefined} />
                </span>
                {#if entry.amount !== undefined}<span class="hidden shrink-0 pl-2 text-muted tabular-nums sm:inline">{entry.amount}</span>{/if}
            </button>
        </li>
    {/each}
</ul>
