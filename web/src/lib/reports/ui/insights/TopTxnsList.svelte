<!-- Top Transactions (Box 10): the largest transactions in the current period by
     base-commodity money moved. A month of posted recognition entries is ONE
     line: "Recognition, Nov · $41,250 (37 entries)", opening
     that month in the journal with its group row expanded. -->
<script lang="ts">
    import {openRecognitionMonth} from "#lib/journal/openJournal.js";
    import InfoTip from "#ui/components/InfoTip.svelte";
    import type {AmountStyle} from "#lib/domain/types.js";
    import type {TopTxn} from "#lib/reports/insightsTypes.js";
    import {shortDay, shortMonth} from "#lib/format/dates.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {fmt} from "./format";
    import {METRIC_HELP} from "./metricHelp";

    let {rows, base, styles, testid}: {rows: TopTxn[]; base: string; styles: ReadonlyMap<string, AmountStyle>; testid?: string} = $props();

    const today = localToday();
</script>

<div class="card border border-base-content/5 bg-base-200 shadow-sm" data-testid={testid}>
    <div class="card-body gap-2 p-4">
        <div class="flex items-center gap-1">
            <div class="text-xs font-semibold tracking-wide text-muted uppercase">Top Transactions</div>
            <InfoTip {...METRIC_HELP.toptxns} placement="bottom-start" />
        </div>
        {#if rows.length === 0}
            <div class="text-sm text-muted">No transactions</div>
        {:else}
            <ul class="flex flex-col gap-1.5">
                {#each rows as row (row.index)}
                    <li class="flex items-center justify-between gap-3 text-sm">
                        {#if row.recognition !== null}
                            {@const recognition = row.recognition}
                            <!-- A button, not a link: the journal page may already be mounted
                                 (this panel lives on it), so the filter is set in the store. -->
                            <button
                                type="button"
                                class="min-w-0 link cursor-pointer text-left link-hover"
                                onclick={() => void openRecognitionMonth(recognition.month, reportFilter.within)}
                                title="Show {recognition.count} recognition entries in the journal"
                                data-testid="top-txn-recognition"
                            >
                                <span class="block truncate">Recognition, {shortMonth(recognition.month, today)}</span>
                                <span class="text-xs text-muted">
                                    {recognition.count}
                                    {recognition.count === 1 ? "entry" : "entries"} · {recognition.month}
                                </span>
                            </button>
                        {:else}
                            <span class="min-w-0">
                                <span class="block truncate" title={row.description}>{row.description || "(no description)"}</span>
                                <span class="text-xs text-muted">{shortDay(row.date, today)}</span>
                            </span>
                        {/if}
                        <span class="font-mono whitespace-nowrap tabular-nums">{fmt(base, row.amount, styles)}</span>
                    </li>
                {/each}
            </ul>
        {/if}
    </div>
</div>
