<script lang="ts">
    // A few entries that use a name, to tell what it is for.
    import {groupDigits} from "../bookMapping";
    import type {SourceExample} from "../importTypes";

    let {name, examples}: {name: string; examples: readonly SourceExample[] | "loading" | "failed" | null} = $props();
</script>

<div class="rounded-box bg-base-200/60 p-2" data-testid="book-examples">
    {#if examples === null || examples === "loading"}
        <p class="text-sm text-muted"><span class="loading loading-xs loading-spinner"></span> Finding a few entries</p>
    {:else if examples === "failed"}
        <p class="text-sm text-error-text" role="alert">These entries couldn't be read. Close this and open it again to retry.</p>
    {:else}
        <ul class="flex flex-col divide-y divide-base-content/10" aria-label={`Entries with ${name}`}>
            {#each examples as example, i (i)}
                <li class="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 py-1 text-sm @3xl:grid-cols-[6rem_minmax(0,1fr)_minmax(0,1fr)_7rem]">
                    <span class="order-3 text-xs text-muted tabular-nums @3xl:order-none @3xl:text-sm">{example.date}</span>
                    <span class="min-w-0">
                        <span class="block truncate">{example.payee === "" ? "(no payee)" : example.payee}</span>
                        {#if example.memo !== null || example.number !== null}
                            <span class="block truncate text-xs text-muted">
                                {[example.number === null ? null : `No. ${example.number}`, example.memo].filter((part) => part !== null).join(", ")}
                            </span>
                        {/if}
                    </span>
                    <span class="order-4 min-w-0 truncate text-right text-xs text-muted @3xl:order-none @3xl:text-left @3xl:text-sm">
                        {example.others.length === 0 ? "" : `with ${example.others.join(", ")}`}
                    </span>
                    <span class="text-right tabular-nums">{example.amount === null ? "" : groupDigits(example.amount)}</span>
                </li>
            {/each}
        </ul>
    {/if}
</div>
