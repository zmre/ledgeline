<script lang="ts">
    // Settings → Prices → Exchange rates: which of the books' currencies get
    // a rate fetched from Yahoo beside the stock prices (`fx_rates.rs`).
    //
    // Shown only for books holding two or more currencies (the engine lists
    // none otherwise), and only where the engine keeps the settings: it reads
    // the list itself when it fetches, so a list kept in the browser would
    // tick boxes that fetch nothing.
    //
    // Each box saves at once and the prices status is read again after the
    // engine has the list, so the Update prices button on Holdings knows at
    // once whether a rate is due. ↑/↓ move between the boxes, Space ticks.
    import {untrack} from "svelte";
    import {ratePair, rateUse} from "#lib/holdings/exchangeRates.js";
    import type {PriceRate} from "#lib/holdings/pricesTypes.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {pricesStore} from "#lib/stores/prices.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";

    // Read again on a reconnect and after the journal changes: which
    // currencies the books hold, and when each was last used, follow both.
    const loadKey = $derived({url: settings.serverUrl, nonce: settings.serverNonce, changes: journal.changes});
    $effect(() => {
        const {url} = loadKey;
        if (url !== null && settings.engineKeepsPrefs) untrack(() => void pricesStore.reloadStatus(url));
    });

    const status = $derived(pricesStore.status.value);
    const rates = $derived(status?.rates ?? []);
    const shown = $derived(settings.engineKeepsPrefs && rates.length > 0);
    const ticked = $derived(new Set(settings.exchangeRates));

    async function tick(commodity: string, on: boolean): Promise<void> {
        const current = settings.exchangeRates;
        const keep = (c: string): boolean => (c === commodity ? on : current.includes(c));
        // The books' order, most used first; a ticked currency the books no
        // longer list (set in ledgeline.toml, say) stays ticked.
        const offered = rates.map((rate) => rate.commodity);
        const elsewhere = current.filter((c) => !offered.includes(c));
        await settings.setExchangeRates([...offered.filter(keep), ...elsewhere]);
        const url = settings.serverUrl;
        if (url !== null) await pricesStore.reloadStatus(url);
    }

    const pinned = $derived(settings.isPinned("exchangeRates"));
    let pinBusy = $state(false);
    async function pin(on: boolean): Promise<void> {
        pinBusy = true;
        try {
            await settings.pinToLedger("exchangeRates", on);
        } finally {
            pinBusy = false;
        }
    }

    let list = $state<HTMLUListElement | null>(null);
    /** ↓/↑ move focus through the boxes that can be ticked. */
    function onKey(event: KeyboardEvent): void {
        if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
        const boxes = [...(list?.querySelectorAll<HTMLInputElement>("input:not([disabled])") ?? [])];
        const at = boxes.indexOf(event.currentTarget as HTMLInputElement);
        if (at < 0) return;
        event.preventDefault();
        boxes[Math.min(Math.max(at + (event.key === "ArrowDown" ? 1 : -1), 0), boxes.length - 1)]?.focus();
    }

    /** Where its next rate goes, when it can be fetched. */
    const destination = (rate: PriceRate): string =>
        rate.yahooTicker === null || rate.journalId === null ? "" : ` · to ${rate.journalId}${rate.create ? " (a new file)" : ""}`;
</script>

{#if shown}
    <section class="mt-8 flex max-w-3xl flex-col gap-4" data-testid="settings-exchange-rates">
        <div class="flex flex-wrap items-baseline justify-between gap-2">
            <h2 class="text-base font-semibold">Exchange rates</h2>
            {#if settings.canPinToLedger}
                <label class="flex cursor-pointer items-center gap-2 text-sm">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        checked={pinned}
                        disabled={pinBusy}
                        onchange={(e) => void pin(e.currentTarget.checked)}
                        data-testid="exchange-rates-pin"
                    />
                    Keep in this ledger's <code>ledgeline.toml</code>
                </label>
            {/if}
        </div>

        <p class="text-sm text-muted">
            These books hold more than one currency. Tick one to fetch its exchange rate from Yahoo Finance and keep it as a <code>P</code> line beside your
            prices, priced in {status?.ratesIn ?? "the books' main currency"} unless the books already price it in another currency. Reports that show amounts in
            one currency use these rates, in Ledgeline and in hledger.
        </p>

        <ul class="flex flex-col gap-2" bind:this={list} data-testid="exchange-rates">
            {#each rates as rate (rate.commodity)}
                {@const on = ticked.has(rate.commodity)}
                <li>
                    <label class="flex cursor-pointer items-start gap-3">
                        <input
                            type="checkbox"
                            class="checkbox mt-0.5 checkbox-sm"
                            checked={on}
                            disabled={rate.yahooTicker === null && !on}
                            onchange={(e) => void tick(rate.commodity, e.currentTarget.checked)}
                            onkeydown={onKey}
                            data-testid="exchange-rate-{rate.commodity}"
                        />
                        <span class="flex flex-col">
                            <span>
                                <span class="font-medium">{rate.commodity}</span>
                                {#if rate.code !== null && rate.code !== rate.commodity}<span class="text-sm text-muted">{rate.code}</span>{/if}
                            </span>
                            <span class="text-sm text-muted" data-testid="exchange-rate-detail">{ratePair(rate)} · {rateUse(rate)}{destination(rate)}</span>
                        </span>
                    </label>
                </li>
            {/each}
        </ul>

        <div class="flex flex-col gap-2 text-sm text-muted">
            <p>
                A rate is fetched only for the dates its currency is held or used. <span class="font-medium">Update prices</span> on Holdings → Stocks fetches the
                latest rate for each ticked currency held or used since the last close. With automatic price updates on, Ledgeline also fills in a weekly rate for
                the past weeks set above, up to the last day the currency was held or used. Once its balance is back to zero, no more rates are fetched: tick € for
                a trip and you get rates for the trip's dates, then they stop.
            </p>
            <p>
                Nothing is fetched until you click <span class="font-medium">Update prices</span> or turn on automatic updates, and Yahoo Finance learns only which
                currencies you hold. Each rate goes where that currency's rates already are, else where a new stock's prices would go, in date order.
            </p>
            <p>
                {#if pinned}
                    This list is kept in this ledger's <code>ledgeline.toml</code>.
                {:else}
                    This list is kept for this ledger only.
                {/if}
            </p>
        </div>
    </section>
{/if}
