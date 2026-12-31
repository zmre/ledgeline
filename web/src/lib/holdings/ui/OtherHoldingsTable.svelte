<!-- Other holdings table: one row per tracked asset that is neither a
     security nor cash — a house, a van, a partnership interest. Columns: Name,
     Account, Holding, Value, Cost, Change, Change %.

     Deliberately HoldingsTable's twin, down to the sortButton/money snippets,
     the right-aligned `font-mono tabular-nums` numeric cells and the engine
     `tfoot`: the two tabs sit one click apart under one scope bar, so a reader
     moving between them should not have to relearn what a cell means. Default
     order is the engine's (value desc, unpriced last, then by account); clicking
     a header sorts client-side via sortOtherHoldings — numeric columns start
     desc, text columns asc, second click flips, nulls always last.

     What differs, and why:
       - The row key is the ACCOUNT, not a symbol. Rows are flat, one per
         posting-bearing account, and two accounts may share a `name:` tag.
       - "Holding" shows the balance as written ("1 HOUSE") and is BLANK when the
         only commodity is the base — see formatHeldCommodities.
       - There is no Price column. A house has no per-unit quote worth a column;
         its value IS the row.
       - Only Value and Cost get totals, and they are the ENGINE's, never
         recomputed here, so the honest-totals rule holds: an unpriced row
         contributes to nothing and raises the warning shown above this table
         instead.
       - Money is in each row's currency, as on Stocks: as recorded, the one its
         balance is in (or priced in, for `1 HOUSE`); under Show in, the one
         chosen. Rows in two currencies or more get a totals row each. -->
<script lang="ts">
    import {toNumber, type Dec} from "#lib/domain/money.js";
    import {signClass} from "#lib/format/sign.js";
    import type {CurrencyTotals, GainPeriod, OtherHolding, OtherHoldingsReport} from "#lib/holdings/types.js";
    import {openFromReport} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {gainWindowSuffix} from "./gainPeriod";
    import {EM_DASH, formatGainPct, formatHeldCommodities, keepCurrenciesTogether, OTHER_MONEY_SORT_KEYS, sortOtherHoldings, type OtherSortKey} from "./view";

    let {
        holdings,
        totals,
        byCurrency = [],
        base,
        format,
        formatUnits,
        gainPeriod = "all",
        selected = new Set<string>(),
        onSelect,
    }: {
        holdings: OtherHolding[];
        totals: OtherHoldingsReport["totals"];
        /** The totals per currency, the report's own first. Two or more: a totals row each. */
        byCurrency?: readonly CurrencyTotals<OtherHoldingsReport["totals"]>[];
        /** The report's base commodity — with a row's currency, decides which Holding cells stay blank. */
        base: string;
        /** Money in `commodity` (the base when absent), exact, 2dp-capped (the page's shared formatter). */
        format: (v: Dec, commodity?: string) => string;
        /** One held commodity as the journal writes it, e.g. "1 HOUSE". */
        formatUnits: (commodity: string, qty: Dec) => string;
        gainPeriod?: GainPeriod;
        /** The holdings filter: these rows (accounts) are highlighted. Every row is still listed. */
        selected?: ReadonlySet<string>;
        /** A row was clicked (or `f` pressed on the cursor row): filter the chart to that account. */
        onSelect?: (account: string) => void;
    } = $props();

    // Window tag on the Change header so a YTD/12mo figure isn't read as all-time.
    const changeHeader = $derived(`Change${gainWindowSuffix(gainPeriod)}`);

    /** Columns whose first click sorts desc (big numbers first); the rest start asc. */
    const DESC_FIRST: ReadonlySet<OtherSortKey> = new Set(["value", "cost", "change", "changePct"]);

    let sort = $state<{key: OtherSortKey; dir: "asc" | "desc"} | null>(null); // null = engine default order (value desc)
    const rows = $derived.by(() => {
        if (sort === null) return holdings;
        const sorted = sortOtherHoldings(holdings, sort.key, sort.dir);
        return OTHER_MONEY_SORT_KEYS.has(sort.key) ? keepCurrenciesTogether(sorted, holdings) : sorted;
    });
    const totalRows = $derived(
        byCurrency.length >= 2
            ? byCurrency.map((group) => ({
                  currency: group.currency as string | undefined,
                  totals: group.totals,
                  count: holdings.filter((h) => h.currency === group.currency).length,
              }))
            : [{currency: undefined, totals, count: holdings.length}]
    );

    function toggleSort(key: OtherSortKey): void {
        if (sort !== null && sort.key === key) sort = {key, dir: sort.dir === "asc" ? "desc" : "asc"};
        else sort = {key, dir: DESC_FIRST.has(key) ? "desc" : "asc"};
    }

    const ariaSort = (key: OtherSortKey): "ascending" | "descending" | undefined =>
        sort !== null && sort.key === key ? (sort.dir === "asc" ? "ascending" : "descending") : undefined;

    // Keyed on account over the SORTED rows, so clicking a column header keeps
    // you on the same asset rather than on whatever slid into that position.
    const cursor = listCursor(
        () => rows,
        (h) => h.account
    );

    function move(delta: number): void {
        cursor.move(delta);
        // The page scrolls here, not a container, and every row is mounted (not
        // virtualized) — so `scrollIntoView` is the honest mechanism.
        document.querySelector(`[data-testid="other-holding-${CSS.escape(String(cursor.key ?? ""))}"]`)?.scrollIntoView({block: "nearest"});
    }

    // Its own layer id: the two tables never mount together (the page branches on
    // the tab), but a shared id would make the survivor of a re-registration
    // ambiguous, and `id` is the debug handle that says which one is live.
    registerKeys({
        id: "other-holdings-table",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next holding", group: "Holdings", run: () => move(1)},
            {keys: "ArrowDown", label: "Next holding", group: "Holdings", run: () => move(1)},
            {keys: "k", label: "Previous holding", group: "Holdings", run: () => move(-1)},
            {keys: "ArrowUp", label: "Previous holding", group: "Holdings", run: () => move(-1)},
            {keys: "g g", label: "First holding", group: "Holdings", run: () => (cursor.first(), move(0))},
            {keys: "G", label: "Last holding", group: "Holdings", run: () => (cursor.last(), move(0))},
            {keys: "Escape", label: "Clear the cursor", group: "Holdings", run: () => cursor.clear()},
            {
                keys: "f",
                label: "Chart only this holding (again: all)",
                group: "Holdings",
                run: () => {
                    const holding = cursor.item;
                    if (holding !== null) onSelect?.(holding.account);
                },
            },
            {
                keys: "Enter",
                label: "Show this holding in the journal",
                group: "Holdings",
                run: () => {
                    const holding = cursor.item;
                    // One account per row here, unlike a stock that can span two brokerages.
                    if (holding !== null) void openFromReport({accounts: [holding.account], preset: "all", pin: {account: holding.account}});
                },
            },
        ],
    });

    /**
     * A click anywhere on a row filters the chart to it and puts
     * the keyboard cursor there — except a click on a control inside the row
     * (the basis tooltip's button), which keeps doing only its own thing.
     */
    function clickRow(event: MouseEvent, account: string): void {
        if (onSelect === undefined) return;
        if (event.target instanceof Element && event.target.closest("button, a, input, select") !== null) return;
        cursor.to(rows.findIndex((h) => h.account === account));
        onSelect(account);
    }
</script>

{#snippet sortButton(key: OtherSortKey, label: string)}
    <button type="button" class="cursor-pointer whitespace-nowrap" onclick={() => toggleSort(key)}>
        {label}{#if sort !== null && sort.key === key}<span aria-hidden="true">{sort.dir === "asc" ? " ▲" : " ▼"}</span>{/if}
    </button>
{/snippet}

{#snippet money(v: Dec | null, commodity: string | undefined)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={toNumber(v) < 0 ? "text-error-text" : ""}>{format(v, commodity)}</span>
    {/if}
{/snippet}

{#snippet changeMoney(v: Dec | null, commodity: string | undefined)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={signClass(toNumber(v))}>{format(v, commodity)}</span>
    {/if}
{/snippet}

<!-- As HoldingsTable: a sticky name column, and below md the account rides
     under the name instead of taking a second column. -->
<div class="ll-sticky-col overflow-x-auto rounded-box border border-base-content/10">
    <table class="table table-zebra table-sm" data-testid="other-holdings-table">
        <thead>
            <!-- Every header is a <th scope="col">, never a <td>: aria-sort is only
                 valid on a columnheader, so on a <td> the sort state was announced to
                 nobody, and the numeric cells below had no column association at all.
                 HoldingsTable is this header's deliberate twin — keep them in lockstep. -->
            <tr>
                <th scope="col" aria-sort={ariaSort("name")}>{@render sortButton("name", "Name")}</th>
                <th scope="col" class="hidden md:table-cell" aria-sort={ariaSort("account")}>{@render sortButton("account", "Account")}</th>
                <th scope="col" class="text-right">Holding</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("value")}>{@render sortButton("value", "Value")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("cost")}>{@render sortButton("cost", "Cost")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("change")}>{@render sortButton("change", changeHeader)}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("changePct")}>{@render sortButton("changePct", "Change %")}</th>
            </tr>
        </thead>
        <tbody>
            {#each rows as h (h.account)}
                {@const chosen = selected.has(h.account)}
                <tr
                    data-testid="other-holding-{h.account}"
                    class={[cursor.key === h.account ? "bg-primary/25" : chosen && "bg-primary/10", onSelect !== undefined && "cursor-pointer"]}
                    aria-current={cursor.key === h.account ? "true" : undefined}
                    data-selected={chosen ? "true" : undefined}
                    onclick={(event) => clickRow(event, h.account)}
                >
                    <th class="min-w-32 font-normal whitespace-normal md:whitespace-nowrap" title={h.account}>
                        {h.name}<span class="block text-xs [overflow-wrap:anywhere] text-muted md:hidden">{h.account}</span>
                    </th>
                    <th class="hidden font-normal whitespace-nowrap text-muted md:table-cell">{h.account}</th>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums" data-testid="held-{h.account}">
                        {formatHeldCommodities(h.commodities, h.currency ?? base, formatUnits)}
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(h.value, h.currency)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(h.cost, h.currency)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render changeMoney(h.change, h.currency)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        <span class={h.changePct === null ? "text-muted" : signClass(h.changePct)}>{formatGainPct(h.changePct)}</span>
                    </td>
                </tr>
            {/each}
        </tbody>
        <tfoot>
            {#each totalRows as row, index (row.currency ?? "")}
                <tr
                    class={["bg-base-200 text-sm font-bold text-base-content", index === 0 && "border-t border-base-content/20"]}
                    data-testid={row.currency === undefined ? "other-holdings-totals" : `other-holdings-totals-${row.currency}`}
                >
                    <th class="font-bold whitespace-nowrap">
                        {#if row.currency === undefined}
                            Total ({row.count} holdings):
                        {:else}
                            Total in {row.currency} ({row.count} holding{row.count === 1 ? "" : "s"}):
                        {/if}
                    </th>
                    <th class="hidden md:table-cell"></th>
                    <td></td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(row.totals.value, row.currency)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(row.totals.cost, row.currency)}</td>
                    <td></td>
                    <td></td>
                </tr>
            {/each}
        </tfoot>
    </table>
</div>
