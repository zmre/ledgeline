<!-- Holdings details table: one row per held stock. Columns: Name,
     Symbol, Shares, Basis, Price, Price date, Market value, Unrealized ($),
     Gain %, Realized ($).
     Default order is the engine's (market value desc, unpriced last);
     clicking a header sorts client-side via sortHoldings — numeric columns
     start desc, text/date columns asc, second click flips, nulls always
     last. The Basis cell carries a daisyUI tooltip with the date the current
     position was opened ("First basis YYYY-MM-DD"), reachable by tap/keyboard
     via a focusable button (same pattern as CommentIndicator); tooltip-left
     because top/bottom tooltips on the first/last rows can still clip
     against the wrapper's vertical overflow edges (overflow-x non-visible
     forces overflow-y to auto per CSS). The wrapper scrolls horizontally
     only, for small screens — vertical scrolling belongs to the page.
     Right-aligned numerics via the exact domain formatters (2dp display
     cap), em-dash for null cells, negatives in text-error-text (gain cells
     additionally show positives in text-success), "inferred" badge when the
     price came from a cost annotation instead of a P directive. A tfoot
     totals row (always below the body, whatever the sort) shows the ENGINE's
     totals — never recomputed here, so the honest-totals rule holds: basis
     is an em-dash when any holding is tainted or unpriced, matching the stat
     tiles. Basis, Market value and Realized get totals; the Realized total
     also counts positions sold out over the period, which have no row
     (`report.closed`), so it can exceed the column's sum. Unrealized + Realized
     is hledger's `bal --gain` (basis parity).

     Every money cell is in its row's currency (`currency`): as recorded, the
     one the holding is quoted in; under Show in, the one chosen, unless no
     price converts it. Rows in two currencies or more get one totals row per
     currency (`byCurrency`), and a sort on a money column keeps each
     currency's rows together. A converted gain shows its two parts under it:
     what the price did and what the exchange rate did. -->
<script lang="ts">
    import {toNumber, type Dec} from "#lib/domain/money.js";
    import {signClass} from "#lib/format/sign.js";
    import type {CurrencyTotals, GainPeriod, Holding, HoldingsTotals} from "#lib/holdings/types.js";
    import {openFromReport} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {gainWindowSuffix} from "./gainPeriod";
    import {EM_DASH, formatGainPct, formatShares, gainSplit, keepCurrenciesTogether, MONEY_SORT_KEYS, sortHoldings, type SortKey} from "./view";

    let {
        holdings,
        totals,
        byCurrency = [],
        format,
        gainPeriod = "all",
        selected = new Set<string>(),
        onSelect,
        onTrack,
        methodOf,
    }: {
        holdings: Holding[];
        totals: HoldingsTotals;
        /** The totals per currency, the report's own first. Two or more: a totals row each. */
        byCurrency?: readonly CurrencyTotals<HoldingsTotals>[];
        /** Money in `commodity`, the report's base when absent. */
        format: (v: Dec, commodity?: string) => string;
        gainPeriod?: GainPeriod;
        /** The holdings filter: these rows are highlighted. Every row is still listed. */
        selected?: ReadonlySet<string>;
        /** A row was clicked (or `f` pressed on the cursor row): filter the chart to that symbol. */
        onSelect?: (symbol: string) => void;
        /** `T` on a row: track that holding's lots. Absent when the book can't be edited. */
        onTrack?: (symbol: string) => void;
        /** The lot method a `lots:` tag tracks a symbol by, or null: shown as a badge on the row. */
        methodOf?: (symbol: string) => string | null;
    } = $props();

    // Window tag on the gain headers so a YTD/12mo gain number isn't read as all-time.
    const gainHeader = $derived(`Unrealized${gainWindowSuffix(gainPeriod)}`);
    const realisedHeader = $derived(`Realized${gainWindowSuffix(gainPeriod)}`);

    /** Columns whose first click sorts desc (big numbers first); the rest start asc. */
    const DESC_FIRST: ReadonlySet<SortKey> = new Set(["shares", "basis", "price", "marketValue", "gain", "gainPct", "realised"]);

    let sort = $state<{key: SortKey; dir: "asc" | "desc"} | null>(null); // null = engine default order (market value desc)
    const rows = $derived.by(() => {
        if (sort === null) return holdings;
        const sorted = sortHoldings(holdings, sort.key, sort.dir);
        return MONEY_SORT_KEYS.has(sort.key) ? keepCurrenciesTogether(sorted, holdings) : sorted;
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

    function toggleSort(key: SortKey): void {
        if (sort !== null && sort.key === key) sort = {key, dir: sort.dir === "asc" ? "desc" : "asc"};
        else sort = {key, dir: DESC_FIRST.has(key) ? "desc" : "asc"};
    }

    const ariaSort = (key: SortKey): "ascending" | "descending" | undefined =>
        sort !== null && sort.key === key ? (sort.dir === "asc" ? "ascending" : "descending") : undefined;

    // Keyed on symbol over the SORTED rows, so clicking a column header keeps
    // you on the same holding rather than on whatever slid into that position.
    const cursor = listCursor(
        () => rows,
        (h) => h.symbol
    );

    function move(delta: number): void {
        cursor.move(delta);
        // The page scrolls here, not a container, and every row is mounted (not
        // virtualized) — so `scrollIntoView` is the honest mechanism, unlike in
        // the journal's virtual list.
        document.querySelector(`[data-testid="holding-${CSS.escape(String(cursor.key ?? ""))}"]`)?.scrollIntoView({block: "nearest"});
    }

    // "Holdings", not "Journal". These borrowed the Journal heading while this
    // table was the page's only keyboard surface; the Other tab added a second (the
    // tab strip), and one feature filed under two headings in the help drawer is
    // how a reader stops trusting the drawer.
    registerKeys({
        id: "holdings-table",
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
                    if (holding !== null) onSelect?.(holding.symbol);
                },
            },
            {
                keys: "T",
                label: "Track lots for this holding…",
                group: "Holdings",
                enabled: () => onTrack !== undefined && cursor.item !== null,
                run: () => {
                    const holding = cursor.item;
                    if (holding !== null) onTrack?.(holding.symbol);
                },
            },
            {
                keys: "Enter",
                label: "Show this holding in the journal",
                group: "Holdings",
                run: () => {
                    const holding = cursor.item;
                    // A holding can span several accounts (the same stock in two
                    // brokerages), so all of them go into the filter. The running
                    // balance — in SHARES of this symbol — is pinned only
                    // for a single account: with two there is no one to pin.
                    if (holding === null) return;
                    const only = holding.accounts.length === 1 ? holding.accounts[0] : null;
                    void openFromReport({
                        accounts: holding.accounts,
                        preset: "all",
                        ...(only === null ? {} : {pin: {account: only, commodity: holding.symbol}}),
                    });
                },
            },
        ],
    });

    /**
     * A click anywhere on a row filters the chart to it and puts
     * the keyboard cursor there — except a click on a control inside the row
     * (the basis tooltip's button), which keeps doing only its own thing.
     */
    function clickRow(event: MouseEvent, symbol: string): void {
        if (onSelect === undefined) return;
        if (event.target instanceof Element && event.target.closest("button, a, input, select") !== null) return;
        cursor.to(rows.findIndex((h) => h.symbol === symbol));
        onSelect(symbol);
    }
</script>

{#snippet sortButton(key: SortKey, label: string)}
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

{#snippet gainMoney(v: Dec | null, commodity: string | undefined)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={signClass(toNumber(v))}>{format(v, commodity)}</span>
    {/if}
{/snippet}

<!-- When the table is wider than the screen the name column stays put while
     the figures scroll under it (`.ll-sticky-col`, app.css). Below md the
     symbol rides under the name instead of taking a second column. -->
<div class="ll-sticky-col overflow-x-auto rounded-box border border-base-content/10">
    <table class="table table-zebra table-sm" data-testid="holdings-table">
        <thead>
            <!-- Every header is a <th scope="col">, never a <td>: aria-sort is only
                 valid on a columnheader, so on a <td> the sort state was announced to
                 nobody, and the numeric cells below had no column association at all.
                 text-left pins the alignment the old <td> had by default (a bare <th>
                 centers). OtherHoldingsTable is this header's deliberate twin. -->
            <tr>
                <th scope="col" aria-sort={ariaSort("name")}>{@render sortButton("name", "Name")}</th>
                <th scope="col" class="hidden md:table-cell" aria-sort={ariaSort("symbol")}>{@render sortButton("symbol", "Symbol")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("shares")}>{@render sortButton("shares", "Shares")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("basis")}>{@render sortButton("basis", "Basis")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("price")}>{@render sortButton("price", "Price")}</th>
                <th scope="col" class="text-left" aria-sort={ariaSort("priceDate")}>{@render sortButton("priceDate", "Price date")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("marketValue")}>{@render sortButton("marketValue", "Market value")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("gain")}>{@render sortButton("gain", gainHeader)}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("gainPct")}>{@render sortButton("gainPct", "Gain %")}</th>
                <th scope="col" class="text-right" aria-sort={ariaSort("realised")}>{@render sortButton("realised", realisedHeader)}</th>
            </tr>
        </thead>
        <tbody>
            {#each rows as h (h.symbol)}
                {@const chosen = selected.has(h.symbol)}
                {@const split = gainSplit(h.priceGain, h.currencyGain, (v) => format(v, h.currency))}
                <tr
                    data-testid="holding-{h.symbol}"
                    class={[cursor.key === h.symbol ? "bg-primary/25" : chosen && "bg-primary/10", onSelect !== undefined && "cursor-pointer"]}
                    aria-current={cursor.key === h.symbol ? "true" : undefined}
                    data-selected={chosen ? "true" : undefined}
                    onclick={(event) => clickRow(event, h.symbol)}
                >
                    <th class="min-w-32 font-normal whitespace-normal md:whitespace-nowrap" title={h.accounts.join(", ")}>
                        {h.name}{#if h.name !== h.symbol}<span class="block text-xs font-medium text-muted md:hidden">{h.symbol}</span>{/if}
                    </th>
                    <th class="hidden font-medium md:table-cell">
                        {h.symbol}
                        {#if methodOf?.(h.symbol)}
                            <span class="ml-1 badge badge-ghost badge-xs font-normal" title="Lots tracked by {methodOf(h.symbol)} (L shows them)">
                                {methodOf(h.symbol)}
                            </span>
                        {/if}
                    </th>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums" data-testid="shares-{h.symbol}">{formatShares(h.shares)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        {#if h.firstBasisDate === null}
                            {@render money(h.basis, h.currency)}
                        {:else}
                            <span class="tooltip tooltip-left" data-tip="First basis {h.firstBasisDate}">
                                <button type="button" class="cursor-help">{@render money(h.basis, h.currency)}</button>
                            </span>
                        {/if}
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        {#if h.price === null}
                            <span class="text-muted">{EM_DASH}</span>
                        {:else}
                            {format(h.price.qty, h.currency)}
                            {#if h.price.source === "cost"}
                                <span class="badge badge-ghost align-middle badge-xs" title="No P price directive — inferred from the latest cost annotation">
                                    inferred
                                </span>
                            {/if}
                        {/if}
                    </td>
                    <td class="whitespace-nowrap">
                        {#if h.price === null}
                            <span class="text-muted">{EM_DASH}</span>
                        {:else}
                            {h.price.date}
                        {/if}
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(h.marketValue, h.currency)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        {@render gainMoney(h.gain, h.currency)}
                        {#if split !== null}
                            <span class="tooltip tooltip-left block" data-tip={split.tip}>
                                <button type="button" class="cursor-help text-xs text-muted" data-testid="gain-split-{h.symbol}">{split.text}</button>
                            </span>
                        {/if}
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        <span class={h.gainPct === null ? "text-muted" : signClass(h.gainPct)}>{formatGainPct(h.gainPct)}</span>
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums" data-testid="realised-{h.symbol}">
                        {@render gainMoney(h.realised, h.currency)}
                    </td>
                </tr>
            {/each}
        </tbody>
        <tfoot>
            {#each totalRows as row, index (row.currency ?? "")}
                <tr
                    class={["bg-base-200 text-sm font-bold text-base-content", index === 0 && "border-t border-base-content/20"]}
                    data-testid={row.currency === undefined ? "holdings-totals" : `holdings-totals-${row.currency}`}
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
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(row.totals.basis, row.currency)}</td>
                    <td></td>
                    <td></td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(row.totals.marketValue, row.currency)}</td>
                    <td></td>
                    <td></td>
                    <td
                        class="text-right font-mono whitespace-nowrap tabular-nums"
                        data-testid={row.currency === undefined ? "realised-total" : `realised-total-${row.currency}`}
                    >
                        {@render gainMoney(row.totals.realised, row.currency)}
                    </td>
                </tr>
            {/each}
        </tfoot>
    </table>
</div>
