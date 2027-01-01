<script lang="ts">
    // Did everything in the file arrive? One line that says so, and under it
    // the count it rests on. When something is missing the lines are listed at
    // once, by number, so they can be looked up in the file.
    //
    // The same card before the import, about what would be written, and after
    // it, about the journal as saved.
    import {
        arrivalHeadline,
        arrivalRows,
        earlierNote,
        leftOutWords,
        missingWords,
        newlyMissing,
        oddPlace,
        offBalances,
        unsureBalances,
        type ArrivalRow,
    } from "../bookArrival";
    import {groupDigits, withDigitsGrouped} from "../bookMapping";
    import type {Arrival, ArrivalMissing, ArrivalSum} from "../importTypes";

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
    const off = $derived([...offBalances(arrival), ...unsureBalances(arrival)]);
    const wrong = $derived(missing > 0 || off.some((sum) => !sum.isKnown));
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

{#snippet balance(sum: ArrivalSum)}
    <li class="py-2" data-testid="arrival-balance" data-account={sum.account}>
        <p>{withDigitsGrouped(sum.message)}</p>
        <p class="text-xs text-muted tabular-nums">
            {sum.account}: {groupDigits(sum.inFile)} in the file, {groupDigits(sum.inBooks)} in your journal
        </p>
        {#if sum.records.length > 0}
            <details open={sum.records.length <= 5}>
                <summary class="cursor-pointer text-xs text-muted">{sum.difference === null ? "What to look at" : "What makes the difference"}</summary>
                <ul class="max-h-60 overflow-auto">
                    {#each sum.records as odd, i (i)}
                        <li class="flex flex-wrap gap-x-3 py-0.5" data-testid="arrival-odd">
                            <span class="w-20 shrink-0 text-muted tabular-nums">{oddPlace(odd)}</span>
                            <span class="min-w-0 grow [overflow-wrap:anywhere]">{[odd.date, odd.payee].filter((part) => part !== "").join(", ")}</span>
                            <span class="shrink-0 tabular-nums">{groupDigits(odd.amount)}</span>
                        </li>
                    {/each}
                </ul>
                {#if sum.recordsTotal > sum.records.length}<p class="text-xs text-muted">And {count(sum.recordsTotal - sum.records.length)} more.</p>{/if}
            </details>
        {/if}
    </li>
{/snippet}

<section
    class={["flex flex-col gap-2 rounded-box border p-3", wrong ? "border-warning/60 bg-warning/5" : saved ? "border-success/50" : "border-base-content/10"]}
    aria-label={saved ? "What arrived" : "What will arrive"}
    data-testid="arrival"
    data-missing={missing}
>
    <h3 class={["flex items-baseline gap-2 font-semibold tracking-tight", saved ? "text-lg" : "text-sm"]} data-testid="arrival-headline">
        <span class={wrong ? "text-warning" : "text-success"} aria-hidden="true">{wrong ? "!" : off.length > 0 ? "·" : "✓"}</span>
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
    {#if off.length > 0}
        <ul class="divide-y divide-base-content/10 text-sm" data-testid="arrival-balances">
            {#each off as sum (sum.account)}{@render balance(sum)}{/each}
        </ul>
    {:else if arrival.balances === null}
        <p class="text-sm text-muted" data-testid="arrival-balances-later">
            Your answers under Probably the same change what the accounts come to. Each is compared with the file again once it is imported.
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
