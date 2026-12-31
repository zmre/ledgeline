<script lang="ts">
    // Did everything in the file arrive? One line that says so, and under it
    // the count it rests on. When something is missing the lines are listed at
    // once, by number, so they can be looked up in the file.
    //
    // The same card before the import, about what would be written, and after
    // it, about the journal as saved.
    import {arrivalHeadline, arrivalRows, earlierNote, leftOutWords, missingWords, newlyMissing, type ArrivalRow} from "../bookArrival";
    import {groupDigits} from "../bookMapping";
    import type {Arrival, ArrivalMissing} from "../importTypes";

    let {
        arrival,
        saved,
        fillable = false,
    }: {
        arrival: Arrival;
        /** The import has been made. */
        saved: boolean;
        /** "Fill in missing details" is offered beside this. */
        fillable?: boolean;
    } = $props();

    const missing = $derived(newlyMissing(arrival));
    const listed = $derived(arrival.missing.filter((item) => !item.earlier));
    const earlier = $derived(arrival.missing.filter((item) => item.earlier));
    const rows = $derived(arrivalRows(arrival));
    const count = (value: number): string => groupDigits(String(value));
</script>

{#snippet rest(row: ArrivalRow)}
    {row.rest.join(", ")}{#if row.missing > 0}{row.rest.length > 0 ? ", " : ""}<span class="font-semibold text-base-content">
            {count(row.missing)} missing
        </span>{/if}
{/snippet}

{#snippet lines(items: readonly ArrivalMissing[])}
    <ul class="max-h-80 divide-y divide-base-content/10 overflow-auto text-sm">
        {#each items as item, i (i)}
            <li class="flex flex-wrap gap-x-3 py-1.5" data-testid="arrival-missing">
                <span class="w-20 shrink-0 text-muted tabular-nums">Line {item.line}</span>
                <span class="min-w-0 grow basis-56 [overflow-wrap:anywhere]">{missingWords(item)}</span>
                <span class="min-w-0 [overflow-wrap:anywhere] text-muted">{[item.date, item.payee].filter((part) => part !== "").join(", ")}</span>
            </li>
        {/each}
    </ul>
{/snippet}

<section
    class={[
        "flex flex-col gap-2 rounded-box border p-3",
        missing > 0 ? "border-warning/60 bg-warning/5" : saved ? "border-success/50" : "border-base-content/10",
    ]}
    aria-label={saved ? "What arrived" : "What will arrive"}
    data-testid="arrival"
    data-missing={missing}
>
    <h3 class={["flex items-baseline gap-2 font-semibold tracking-tight", saved ? "text-lg" : "text-sm"]} data-testid="arrival-headline">
        <span class={missing > 0 ? "text-warning" : "text-success"} aria-hidden="true">{missing > 0 ? "!" : "✓"}</span>
        {arrivalHeadline(arrival, saved)}
    </h3>
    {#if missing > 0}
        <p class="text-sm">
            {#if saved}The rest is in your journal. These lines of the file aren't:{:else}Everything else will. These lines of the file wouldn't be in your
                journal:{/if}
        </p>
        {@render lines(listed)}
        {#if missing > listed.length}<p class="text-sm text-muted">And {count(missing - listed.length)} more.</p>{/if}
        <p class="text-sm text-muted">
            This is a fault in how Ledgeline reads the file, not in your file. Please report it: the line numbers and the letter each line begins with are
            enough to find it.
        </p>
    {/if}
    <details open={saved} class="text-sm">
        <summary class="cursor-pointer text-muted">How that was counted</summary>
        <div class="mt-2 overflow-x-auto">
            <table class="table w-auto table-sm">
                <thead>
                    <tr>
                        <th></th>
                        <th class="text-right">In the file</th>
                        <th class="text-right">{saved ? "In your journal" : "Will be in your journal"}</th>
                        <th class="hidden @2xl:table-cell">The rest</th>
                    </tr>
                </thead>
                <tbody>
                    {#each rows as row (row.part)}
                        <tr data-testid="arrival-row" data-part={row.part}>
                            <th class="font-medium" scope="row">
                                {row.label}
                                <!-- Too narrow for a column of its own. -->
                                <span class="block text-xs font-normal text-muted @2xl:hidden">{@render rest(row)}</span>
                            </th>
                            <td class="text-right tabular-nums">{count(row.inFile)}</td>
                            <td class="text-right tabular-nums">{count(row.inBooks)}</td>
                            <td class="hidden text-muted @2xl:table-cell">{@render rest(row)}</td>
                        </tr>
                    {/each}
                </tbody>
            </table>
        </div>
        <p class="mt-1 text-xs text-muted">
            Counted from the file's own lines, and looked for one by one in {saved ? "the saved journal" : "what will be written"}.
        </p>
        {#if arrival.leftOut.length > 0}
            <p class="mt-2">Lines that aren't used:</p>
            <ul class="list-inside list-disc text-muted" data-testid="arrival-left-out">
                {#each arrival.leftOut as left, i (i)}<li title={`Lines ${left.lines.slice(0, 20).join(", ")}`}>{leftOutWords(left)}</li>{/each}
            </ul>
        {/if}
    </details>
    {#if earlierNote(arrival, fillable) !== null}
        <details class="text-sm" data-testid="arrival-earlier">
            <summary class="cursor-pointer">{earlierNote(arrival, fillable)}</summary>
            <div class="mt-2">{@render lines(earlier)}</div>
        </details>
    {/if}
</section>
