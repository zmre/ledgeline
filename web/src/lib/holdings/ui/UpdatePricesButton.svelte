<!-- Holdings tab, Stocks sub-tab: "Update prices" (a Rust
     port of the user's own `update-prices.sh`, generalized to any hledger
     journal). `+page.svelte` loads `pricesStore.status` alongside the holdings
     report; this component only renders it and drives the two writes.

     Click flow: one write. The engine routes each symbol to its own file —
     where its prices already are, else `prices/<SYM>.prices` — and, in a
     journal with no prices at all, creates `prices/` and includes it (the
     status's `routes` say where each will go). The write goes through
     `pricesStore`, which reloads its own status and the Holdings report
     afterward, so the newly-priced positions' market values update on screen.
     The summary names the file each price went to.

     Beside it, a quiet line about the engine's background updater, when the
     user turned it on: "Prices auto-updated 2 h ago". -->
<script lang="ts">
    import type {Dec} from "#lib/domain/money.js";
    import {autoPricesNote} from "#lib/holdings/autoPrices.js";
    import type {PriceResult} from "#lib/holdings/pricesTypes.js";
    import {pricesStore} from "#lib/stores/prices.svelte.js";

    let {
        format,
    }: {
        /** A price as money: in `commodity` when given (a price the engine wrote in another currency), else in the Holdings base. */
        format: (qty: Dec, commodity?: string) => string;
    } = $props();

    const status = $derived(pricesStore.status.value);
    let error = $state<string | null>(null);
    let lastResults = $state<PriceResult[] | null>(null);
    let lastIncluded = $state<string | null>(null);

    // The wall clock, a minute at a time: enough for "2 h ago" to stay true
    // while the tab sits open, without re-rendering every second.
    let now = $state(Math.floor(Date.now() / 1000));
    $effect(() => {
        const timer = setInterval(() => (now = Math.floor(Date.now() / 1000)), 60_000);
        return () => clearInterval(timer);
    });
    const autoNote = $derived(status === null ? null : autoPricesNote(status.auto, now));

    const OUTCOME_LABEL: Record<PriceResult["outcome"], string> = {
        updated: "updated",
        duplicate: "already up to date",
        "not-found": "no quote found",
        "fetch-error": "fetch failed",
        refused: "not recorded",
    };

    /**
     * Where this click writes is the engine's call, symbol by symbol: the
     * file already holding that symbol's prices, whatever it is called; else
     * its own `prices/<SYM>.prices`. So no file is named here — naming one
     * would only decide where a symbol with no prices goes in a journal that
     * keeps no `prices/` directory, and the engine's default for that (the
     * file holding the most prices) is the right one.
     */
    async function onClick(): Promise<void> {
        error = null;
        lastResults = null;
        lastIncluded = null;
        const outcome = await pricesStore.update();
        if (!outcome.ok) {
            error = outcome.failure.message;
            return;
        }
        lastResults = outcome.result.results;
        lastIncluded = outcome.result.includedAs;
    }
</script>

{#if status !== null && status.editable && status.symbols.length > 0 && status.routes.length > 0}
    <div class="ml-auto flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
        {#if autoNote !== null}
            <span class="text-xs opacity-70" data-testid="auto-prices-note">{autoNote}</span>
        {/if}
        <button type="button" class="btn btn-primary btn-sm" disabled={pricesStore.busy} onclick={() => void onClick()} data-testid="update-prices">
            {#if pricesStore.busy}
                <span class="loading loading-xs loading-spinner"></span>
            {/if}
            Update prices
        </button>
    </div>
{/if}

{#if lastResults !== null}
    {@const updated = lastResults.filter((r) => r.outcome === "updated").length}
    {@const duplicate = lastResults.filter((r) => r.outcome === "duplicate").length}
    {@const missing = lastResults.filter((r) => r.outcome === "not-found" || r.outcome === "fetch-error" || r.outcome === "refused").length}
    {@const warned = lastResults.filter((r) => r.warning !== null)}
    <div class="toast toast-end z-30" data-testid="update-prices-results">
        <div class="alert flex flex-col items-start {warned.length > 0 ? 'alert-warning' : 'alert-success'}">
            <div class="flex w-full items-center justify-between gap-4">
                <span>
                    {updated} price{updated === 1 ? "" : "s"} updated{duplicate > 0 ? `, ${duplicate} already current` : ""}{missing > 0
                        ? `, ${missing} unavailable`
                        : ""}.
                </span>
                <button type="button" class="btn btn-sm" onclick={() => (lastResults = null)}>Dismiss</button>
            </div>
            {#if warned.length > 0}
                <ul class="list-inside list-disc text-xs" data-testid="update-prices-warnings">
                    {#each warned as result (result.symbol + (result.date ?? ""))}
                        <li>{result.warning}</li>
                    {/each}
                </ul>
            {/if}
            {#if missing > 0}
                <ul class="list-inside list-disc text-xs opacity-80">
                    {#each lastResults.filter((r) => r.outcome !== "updated" && r.outcome !== "duplicate") as result (result.symbol)}
                        <li>{result.symbol}: {OUTCOME_LABEL[result.outcome]}</li>
                    {/each}
                </ul>
            {/if}
            {#if lastIncluded !== null}
                <p class="text-xs" data-testid="update-prices-included">Added <code>{lastIncluded}</code> to your main journal.</p>
            {/if}
            {#if updated > 0}
                <ul class="list-inside list-disc text-xs opacity-80">
                    {#each lastResults.filter((r) => r.outcome === "updated") as result (result.symbol)}
                        <li>
                            {result.symbol}: {result.price !== null ? format(result.price, result.commodity ?? undefined) : ""} as of {result.date}{result.name !==
                            null
                                ? ` (${result.name})`
                                : ""}{result.journalId !== null ? ` → ${result.journalId}` : ""}
                        </li>
                    {/each}
                </ul>
            {/if}
        </div>
    </div>
{/if}

{#if error !== null}
    <div class="toast toast-end z-30">
        <div class="alert alert-error">
            <span class="max-w-xs truncate" title={error}>Updating prices failed: {error}</span>
            <button type="button" class="btn btn-sm" onclick={() => (error = null)}>Dismiss</button>
        </div>
    </div>
{/if}
