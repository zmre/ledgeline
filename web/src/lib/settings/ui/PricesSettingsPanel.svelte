<script lang="ts">
    // Settings → Prices: automatic stock price updates, the exchange rates
    // fetched beside them (`ExchangeRatesSettings`, for books in two or more
    // currencies), and the two consents to sending held tickers to Yahoo
    // (classification lookups, intraday quotes). The consents are global
    // only, so they are never pinnable.
    //
    // The engine does the work (`auto_prices.rs`); this panel only edits its
    // two settings. Both are pinnable, like the theme: "Use for this ledger
    // only" writes them to the ledger's ledgeline.toml, so the user's real
    // books can fetch prices while a sample ledger they demo with does not.
    //
    // The help text matters more than the controls. The updater never chooses
    // a file for a journal's FIRST price, so with the setting on and no prices
    // file nothing at all happens — the text says how to start it.
    import {splitIncomeAccounts} from "#lib/holdings/returnIncome.js";
    import {AUTO_PRICES_WEEKS_RANGE, RETURN_INCOME_DEFAULT} from "#lib/settings/uiPrefs.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import ExchangeRatesSettings from "./ExchangeRatesSettings.svelte";

    let pinBusy = $state(false);
    async function pin(pinned: boolean): Promise<void> {
        pinBusy = true;
        try {
            // Both keys together: one setting as far as a person is concerned.
            // Stop at the first refusal: its notice is the one worth reading,
            // and a second attempt would only replace it (or pin half the
            // setting).
            if (!(await settings.pinToLedger("autoPrices", pinned))) return;
            await settings.pinToLedger("autoPricesWeeks", pinned);
        } finally {
            pinBusy = false;
        }
    }

    const pinned = $derived(settings.isPinned("autoPrices"));

    // Which income accounts count as investment return.
    const filters = $derived(settings.returnIncomeAccounts);
    const split = $derived(splitIncomeAccounts(journal.accountClasses, filters));
    const isDefault = $derived(filters.length === RETURN_INCOME_DEFAULT.length && filters.every((f, i) => f === RETURN_INCOME_DEFAULT[i]));
    let draft = $state("");
    function addFilter(text: string): void {
        const filter = text.trim();
        if (filter !== "") settings.returnIncomeAccounts = [...filters, filter];
        draft = "";
    }
    const removeFilter = (filter: string): void => {
        settings.returnIncomeAccounts = filters.filter((f) => f !== filter);
    };
    const returnPinned = $derived(settings.isPinned("returnIncomeAccounts"));
    let returnPinBusy = $state(false);
    async function pinReturn(on: boolean): Promise<void> {
        returnPinBusy = true;
        try {
            await settings.pinToLedger("returnIncomeAccounts", on);
        } finally {
            returnPinBusy = false;
        }
    }
</script>

<section class="flex max-w-3xl flex-col gap-4" data-testid="settings-prices">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h2 class="text-base font-semibold">Automatic price updates</h2>
        {#if settings.canPinToLedger}
            <label class="flex cursor-pointer items-center gap-2 text-sm">
                <input
                    type="checkbox"
                    class="checkbox checkbox-sm"
                    checked={pinned}
                    disabled={pinBusy}
                    onchange={(e) => void pin(e.currentTarget.checked)}
                    data-testid="prices-pin"
                />
                Use for this ledger only
            </label>
        {/if}
    </div>

    <label class="flex cursor-pointer items-center gap-3">
        <input
            type="checkbox"
            class="toggle toggle-primary"
            checked={settings.autoPrices}
            onchange={(e) => (settings.autoPrices = e.currentTarget.checked)}
            data-testid="prices-auto"
        />
        <span>Keep stock prices up to date in the background</span>
    </label>

    <label class="flex flex-wrap items-center gap-3">
        <span>Fill in a weekly closing price for the last</span>
        <!-- The number and its unit wrap as one, never "6" on one line and "weeks" on the next. -->
        <span class="flex items-center gap-3">
            <input
                type="number"
                class="input w-20 input-sm"
                min={AUTO_PRICES_WEEKS_RANGE[0]}
                max={AUTO_PRICES_WEEKS_RANGE[1]}
                step="1"
                value={settings.autoPricesWeeks}
                disabled={!settings.autoPrices}
                onchange={(e) => {
                    settings.autoPricesWeeks = e.currentTarget.valueAsNumber;
                    // Show the clamped value, not what was typed.
                    e.currentTarget.value = String(settings.autoPricesWeeks);
                }}
                data-testid="prices-weeks"
            />
            <span>weeks</span>
        </span>
    </label>

    <div class="flex flex-col gap-2 text-sm text-muted">
        <p>
            Shortly after Ledgeline starts, and about once an hour while it stays open, it checks your journal for stocks that are missing the latest closing
            price, or that have no price in one of the past weeks above. Only those are fetched from Yahoo Finance, the same source the
            <span class="font-medium">Update prices</span> button uses. A week counts as covered by any price dated in it. Weeks before you bought a stock are filled
            in too; weeks after you sold all of it are not. Set the weeks to 0 to fetch only the latest close.
        </p>
        <p>
            Nothing happens until your journal has a file holding prices. Click <span class="font-medium">Update prices</span> once on Holdings → Stocks to
            create a <code>prices/</code> folder with one file per stock. After that, each stock's new prices go to the file that already holds its latest ones,
            in date order, and a stock bought later gets its own new file in <code>prices/</code>.
        </p>
        {#if pinned}
            <p>This ledger has its own setting, kept in its <code>ledgeline.toml</code>.</p>
        {/if}
    </div>
</section>

<ExchangeRatesSettings />

{#if settings.engineKeepsPrefs}
    <section class="mt-8 flex max-w-3xl flex-col gap-4" data-testid="settings-holdings-lookups">
        <h2 class="text-base font-semibold">Sharing your holdings with Yahoo Finance</h2>
        <p class="text-sm text-muted">
            Prices are fetched only when you click <span class="font-medium">Update prices</span> or turn on the automatic updates above. These two send the
            ticker symbols you hold to Yahoo Finance too, and are off until you turn them on. Both are kept for every ledger, never in a ledger's
            <code>ledgeline.toml</code>.
        </p>
        <label class="flex cursor-pointer items-center gap-3">
            <input
                type="checkbox"
                class="toggle toggle-primary"
                checked={settings.holdingsLookups === "on"}
                onchange={(e) => void settings.setHoldingsLookups(e.currentTarget.checked ? "on" : "off")}
                data-testid="prices-holdings-lookups"
            />
            <span>
                Look up sector, asset class and other classifications your commodity tags leave open
                {#if settings.holdingsLookups === "ask"}<span class="text-sm text-muted">
                        (you'll be asked the first time you divide the Holdings pie by one)
                    </span>{/if}
            </span>
        </label>
        <label class="flex cursor-pointer items-center gap-3">
            <input
                type="checkbox"
                class="toggle toggle-primary"
                checked={settings.intradayQuotes}
                onchange={(e) => void settings.setIntradayQuotes(e.currentTarget.checked)}
                data-testid="prices-intraday"
            />
            <span>Show intraday values on Holdings' 1W and 1M views (delayed quotes, refreshed every few minutes while the page is open)</span>
        </label>
        <p class="text-sm text-muted">
            Comparing against a benchmark such as SPY fetches that fund's history only, which says nothing about what you hold, so it needs no setting.
        </p>
    </section>
{/if}

<section class="mt-8 flex max-w-3xl flex-col gap-4" data-testid="settings-return-income">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h2 class="text-base font-semibold">Income that counts as investment return</h2>
        {#if settings.canPinToLedger}
            <label class="flex cursor-pointer items-center gap-2 text-sm">
                <input
                    type="checkbox"
                    class="checkbox checkbox-sm"
                    checked={returnPinned}
                    disabled={returnPinBusy}
                    onchange={(e) => void pinReturn(e.currentTarget.checked)}
                    data-testid="return-income-pin"
                />
                Use for this ledger only
            </label>
        {/if}
    </div>

    <p class="text-sm text-muted">
        When income buys a holding, such as a reinvested dividend or a staking reward, Holdings counts it as a return on your investments, not as money you put
        in. That only applies to income accounts whose name contains one of these words, in any case. Income on other accounts, like an RSU vest or pay in
        shares, counts as new money.
    </p>

    <div class="flex flex-wrap items-center gap-2" data-testid="return-income-filters">
        {#each filters as filter (filter)}
            <span class="badge gap-1 badge-outline">
                {filter}
                <button type="button" class="cursor-pointer" aria-label="Remove {filter}" onclick={() => removeFilter(filter)}>✕</button>
            </span>
        {:else}
            <span class="text-sm text-muted">None: all income counts as new money.</span>
        {/each}
        <form
            class="flex items-center gap-2"
            onsubmit={(e) => {
                e.preventDefault();
                addFilter(draft);
            }}
        >
            <input type="text" class="input w-40 input-sm" placeholder="Add a word" bind:value={draft} maxlength="64" data-testid="return-income-add" />
            <button type="submit" class="btn btn-sm" disabled={draft.trim() === ""}>Add</button>
        </form>
        {#if !isDefault}
            <button type="button" class="btn btn-ghost btn-sm" onclick={() => (settings.returnIncomeAccounts = [...RETURN_INCOME_DEFAULT])}>Reset</button>
        {/if}
    </div>

    {#if split.asReturn.length + split.asNewMoney.length > 0}
        <div class="grid gap-4 text-sm sm:grid-cols-2">
            <div data-testid="return-income-matched">
                <h3 class="font-medium">Counted as return</h3>
                <ul class="mt-1 font-mono text-xs">
                    {#each split.asReturn as account (account)}
                        <li>{account}</li>
                    {:else}
                        <li class="font-sans text-muted">No income account matches.</li>
                    {/each}
                </ul>
            </div>
            <div data-testid="return-income-unmatched">
                <h3 class="font-medium">Counted as new money</h3>
                <ul class="mt-1 font-mono text-xs">
                    {#each split.asNewMoney as account (account)}
                        <li class="flex items-center gap-2">
                            {account}
                            <button type="button" class="btn btn-ghost btn-xs" onclick={() => addFilter(account)} aria-label="Count {account} as return">
                                Add
                            </button>
                        </li>
                    {:else}
                        <li class="font-sans text-muted">None.</li>
                    {/each}
                </ul>
            </div>
        </div>
    {/if}
</section>
