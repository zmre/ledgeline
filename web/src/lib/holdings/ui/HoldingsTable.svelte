<!-- Holdings details table (WP-10): one row per held stock. Columns: Name,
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
     is hledger's `bal --gain` (basis parity, plan 55). -->
<script lang="ts">
    import {toNumber, type Dec} from "#lib/domain/money.js";
    import {signClass} from "#lib/format/sign.js";
    import type {GainPeriod, Holding, HoldingsReport} from "#lib/holdings/types.js";
    import {openJournal} from "#lib/journal/openJournal.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {gainWindowSuffix} from "./gainPeriod";
    import {EM_DASH, formatGainPct, formatShares, sortHoldings, type SortKey} from "./view";

    let {
        holdings,
        totals,
        format,
        gainPeriod = "all",
        selected = new Set<string>(),
        onSelect,
        onTrack,
        methodOf,
    }: {
        holdings: Holding[];
        totals: HoldingsReport["totals"];
        format: (v: Dec) => string;
        gainPeriod?: GainPeriod;
        /** The holdings filter (plan 47): these rows are highlighted. Every row is still listed. */
        selected?: ReadonlySet<string>;
        /** A row was clicked (or `f` pressed on the cursor row): filter the chart to that symbol. */
        onSelect?: (symbol: string) => void;
        /** `T` on a row: track that holding's lots (plan 55 WP6). Absent when the book can't be edited. */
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
    const rows = $derived(sort === null ? holdings : sortHoldings(holdings, sort.key, sort.dir));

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
    // table was the page's only keyboard surface; plans/14 added a second (the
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
                    // balance (plan 36) — in SHARES of this symbol — is pinned only
                    // for a single account: with two there is no one to pin.
                    if (holding === null) return;
                    const only = holding.accounts.length === 1 ? holding.accounts[0] : null;
                    void openJournal({accounts: holding.accounts, preset: "all", ...(only === null ? {} : {pin: {account: only, commodity: holding.symbol}})});
                },
            },
        ],
    });

    /**
     * A click anywhere on a row filters the chart to it (plan 47 D7) and puts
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

{#snippet money(v: Dec | null)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={toNumber(v) < 0 ? "text-error-text" : ""}>{format(v)}</span>
    {/if}
{/snippet}

{#snippet gainMoney(v: Dec | null)}
    {#if v === null}
        <span class="text-muted">{EM_DASH}</span>
    {:else}
        <span class={signClass(toNumber(v))}>{format(v)}</span>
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
                            {@render money(h.basis)}
                        {:else}
                            <span class="tooltip tooltip-left" data-tip="First basis {h.firstBasisDate}">
                                <button type="button" class="cursor-help">{@render money(h.basis)}</button>
                            </span>
                        {/if}
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        {#if h.price === null}
                            <span class="text-muted">{EM_DASH}</span>
                        {:else}
                            {format(h.price.qty)}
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
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(h.marketValue)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render gainMoney(h.gain)}</td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums">
                        <span class={h.gainPct === null ? "text-muted" : signClass(h.gainPct)}>{formatGainPct(h.gainPct)}</span>
                    </td>
                    <td class="text-right font-mono whitespace-nowrap tabular-nums" data-testid="realised-{h.symbol}">{@render gainMoney(h.realised)}</td>
                </tr>
            {/each}
        </tbody>
        <tfoot>
            <tr class="border-t border-base-content/20 bg-base-200 text-sm font-bold text-base-content" data-testid="holdings-totals">
                <th class="font-bold whitespace-nowrap">Total ({holdings.length} holdings):</th>
                <th class="hidden md:table-cell"></th>
                <td></td>
                <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(totals.basis)}</td>
                <td></td>
                <td></td>
                <td class="text-right font-mono whitespace-nowrap tabular-nums">{@render money(totals.marketValue)}</td>
                <td></td>
                <td></td>
                <td class="text-right font-mono whitespace-nowrap tabular-nums" data-testid="realised-total">{@render gainMoney(totals.realised)}</td>
            </tr>
        </tfoot>
    </table>
</div>
