<script lang="ts">
    // Holdings route (now native, and split into sub-tabs): scope
    // bar on top, then a Stocks / Other tab strip, then that tab's screen.
    //
    // Stocks is the original page — collapsible insight section (pie + stat tiles
    // + gainers/losers) and the details table. Other is the account-keyed report
    // for the assets that are neither securities nor cash (a house, a van, a
    // partnership): table + trend, no pie and no gainers/losers, because both say
    // little about three illiquid assets and a pie of "house, car" is a pie of two
    // slices.
    //
    // Both are fetched from the ledgeline-engine /api/holdings[/other][/series]
    // endpoints for the SAME scope and decoded into the domain types, so the UI
    // renders unchanged; scope/as-of changes refetch. The scope AND the tab live
    // in the URL (?asof=&acct=&mode=&gain=&tab=) via the replaceState
    // pattern, through ONE writer — see holdings/ui/urlCodec.ts. Display styles
    // for the base commodity come from the engine's journal metadata (reportStyles).
    //
    // The Stocks chart also switches between Value and Performance
    // (`?view=perf`, the same one writer); see holdings/ui/StocksTrend.svelte.
    //
    // The scope also carries a HOLDINGS filter (`?hold=`), set from the
    // scope bar's dropdown or by clicking a row, a wedge or a gainer. It narrows
    // the chart and the stat tiles only; the table, pie and gainers/losers keep
    // every row and highlight the chosen ones. On a 1wk/1mo window ending today
    // the page also asks the engine for intraday quotes once the normal load has
    // landed, and reloads when any arrived (`intraday`).
    //
    // Money is shown as the Commodities control says (`c`, in the scope bar):
    // as recorded, each holding in the currency it is quoted in, with a
    // totals row per currency; or everything in one currency. The tiles, pie
    // and chart are in the report's own currency, and a note names what else
    // is held. The choice is remembered per ledger, like the reports'.
    import {onMount, untrack} from "svelte";
    import {choiceOffer, followRemembered, type CommodityChoice} from "#lib/components/commodityChoice.js";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import {formatAmount, toNumber, type Dec} from "#lib/domain/money.js";
    import {exportHoldingsXlsx} from "#lib/export/xlsx.js";
    import {styleOf} from "#lib/format/amounts.js";
    import {filteredNames} from "#lib/export/filtered.js";
    import FilterNotes from "#lib/filters/FilterNotes.svelte";
    import FilterOffers from "#lib/filters/FilterOffers.svelte";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import GainersLosers from "#lib/holdings/ui/GainersLosers.svelte";
    import HoldingsPie from "#lib/holdings/ui/HoldingsPie.svelte";
    import HoldingsStats from "#lib/holdings/ui/HoldingsStats.svelte";
    import HoldingsTable from "#lib/holdings/ui/HoldingsTable.svelte";
    import HoldingsTabs from "#lib/holdings/ui/HoldingsTabs.svelte";
    import HoldingsTrend from "#lib/holdings/ui/HoldingsTrend.svelte";
    import StocksTrend from "#lib/holdings/ui/StocksTrend.svelte";
    import OtherHoldingsTable from "#lib/holdings/ui/OtherHoldingsTable.svelte";
    import ScopeBar from "#lib/holdings/ui/ScopeBar.svelte";
    import {noneLeft, type HoldingOption} from "#lib/holdings/ui/selection.js";
    import UpdatePricesButton from "#lib/holdings/ui/UpdatePricesButton.svelte";
    import {startHoldingsUrlSync} from "#lib/holdings/ui/urlSync.js";
    import {
        alsoHeld,
        formatUnitsWith,
        fromCostsNote,
        otherCurrenciesNote,
        partitionShortPositions,
        shortPositionNote,
        unconvertedNote,
    } from "#lib/holdings/ui/view.js";
    import {formatChartValue, formatCompactChartValue} from "#lib/insights/series.js";
    import ExportButton from "#ui/components/ExportButton.svelte";
    import {choiceParams, holdingsData, holdingsScope, holdingsTab, liveFor, otherHoldingsData} from "#lib/stores/holdings.svelte.js";
    import {intraday} from "#lib/stores/intraday.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {pricesStore} from "#lib/stores/prices.svelte.js";
    import {loadJournalWhenReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import HoldingsLotsTable from "#lib/holdings/ui/HoldingsLotsTable.svelte";
    import TrackLotsDialog from "#lib/holdings/ui/TrackLotsDialog.svelte";
    import {trackedMethod} from "#lib/holdings/lots.js";
    import {holdingsLots, lotsStatus, trackLots} from "#lib/stores/lots.svelte.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";

    // Reset the scope and tab from the URL (fresh visits open at today, on
    // Stocks), then mirror changes back (debounced replaceState). The reset
    // re-runs on every navigation that reuses this component — the app-bar
    // Holdings link, back/forward between two /holdings entries — because
    // onMount alone left the store on the old query string (see
    // startHoldingsUrlSync). onMount's return value is its cleanup.
    onMount(() => startHoldingsUrlSync());

    // Load the journal once a server URL is configured (base-commodity styles + the scope-bar account list only).
    loadJournalWhenReady();

    // Fetch the native holdings report + trend whenever the scope changes, the
    // server is first configured, or the user reconnects. The nonce is in the
    // key because a reconnect usually leaves the URL identical (the engine
    // restarted on the same port), and keying on the URL alone meant this page
    // never retried after one (FE-5d). The TAB is deliberately absent from this
    // key: it is not part of the scope, so clicking a tab refetches nothing.
    // `journal.changes`: a refresh or a change on disk redraws what is on screen.
    //
    // Each tab keys on ITS OWN view of the scope (`forTab`): the holdings filter
    // belongs to the tab on screen, and `forTab` keeps an unchanged scope's
    // identity, so clicking a stock refetches the Stocks report and chart but
    // not the Other ones it cannot affect.
    const stockScope = $derived(holdingsScope.forTab("stocks"));
    const otherScope = $derived(holdingsScope.forTab("other"));
    const loadKey = $derived({url: settings.serverUrl, nonce: settings.serverNonce, changes: journal.changes, scope: stockScope});
    const otherLoadKey = $derived({url: settings.serverUrl, nonce: settings.serverNonce, changes: journal.changes, scope: otherScope});
    // The loads run untracked: what they read on the way out (the "Intraday
    // values" setting, via `liveFor`) must not become a reason to reload —
    // ticking it reloads once, through `intradayToggled`.
    $effect(() => {
        const {url, scope} = loadKey;
        if (url !== null) untrack(() => void holdingsData.load(url, scope));
    });
    // Which symbols need a quote follows the journal's commodities and prices,
    // so re-read it when the journal changes. Never at mount: `ensureStatus`
    // above already does that.
    $effect(() => {
        const changed = journal.changes > 0;
        if (changed && settings.serverUrl !== null) void pricesStore.reloadStatus(settings.serverUrl);
    });

    // The "Update prices" button's status (which symbols need a quote, where a
    // fetch can go) is not scope-dependent, so it loads once per (server,
    // reconnect) rather than on every scope change — see `ensureStatus`.
    $effect(() => {
        const {url, nonce} = {url: settings.serverUrl, nonce: settings.serverNonce};
        if (url !== null) void pricesStore.ensureStatus(url, nonce);
    });

    // The Other report is fetched the FIRST time its tab is opened, so
    // a user who never clicks it pays nothing. The latch only ever goes false →
    // true, which is what keeps the load effect below firing on scope changes and
    // NOT on every return to the tab.
    let otherOpened = $state(false);
    $effect(() => {
        if (holdingsTab.value === "other") otherOpened = true;
    });
    $effect(() => {
        const {url, scope} = otherLoadKey;
        if (url !== null && otherOpened) untrack(() => void otherHoldingsData.load(url, scope));
    });

    // Intraday: once a 1wk/1mo, as-of-today Stocks load has
    // landed, ask the engine to refresh its delayed quotes, and reload — the
    // loads already carry `live=1` for such a scope — only if any came back.
    // `intraday.refresh` paces itself (one POST per server per few minutes, one
    // in flight), so the reload this triggers asks again and is refused. A
    // journal with no stock to quote is not asked at all. The "Intraday
    // values" setting is read untracked: ticking it reloads (`intradayToggled`)
    // only once the engine has the setting, and that reload re-runs this.
    $effect(() => {
        const url = settings.serverUrl;
        const loaded = holdingsData.scope;
        const ready = holdingsData.status === "ready";
        const symbols = pricesStore.status.value?.symbols;
        if (url === null || !ready || loaded === null || !untrack(() => liveFor(loaded)) || symbols?.length === 0) return;
        untrack(() => {
            void intraday.refresh(url).then((fresh) => {
                const now = holdingsScope.value;
                if (!fresh || settings.serverUrl !== url || !liveFor(now)) return;
                void holdingsData.load(url, now);
                if (otherOpened) void otherHoldingsData.load(url, now);
            });
        });
    });
    /** "Intraday values" was ticked or cleared, and the engine has it: reload with or without `live=1`. */
    function intradayToggled(): void {
        const url = settings.serverUrl;
        if (url === null) return;
        void holdingsData.load(url, holdingsScope.value);
        if (otherOpened) void otherHoldingsData.load(url, holdingsScope.value);
    }

    // A muted aside on the chart when a live quote was wanted and Yahoo refused.
    const liveHint = $derived(intraday.rateLimited && liveFor(holdingsScope.value) ? "live quotes paused (rate limited)" : null);

    const report = $derived(holdingsData.report);
    const trend = $derived(holdingsData.trend);
    const otherReport = $derived(otherHoldingsData.report);
    const otherTrend = $derived(otherHoldingsData.trend);

    // The Commodities control offers what the open tab's report holds, and
    // stays while the engine refuses the choice, saying why (`choiceOffer`).
    const openData = $derived(holdingsTab.value === "stocks" ? holdingsData : otherHoldingsData);
    const commoditiesOffer = $derived(choiceOffer(openData.report?.commodities, openData.status, openData.error));
    /** The reports' filter, where it picks single transactions: a holding is all of its own, so there are no figures. */
    const noFigures = $derived(openData.view === "data" && openData.report?.filter?.applied === false ? openData.report.filter : null);
    // Remember a choice made in the control, per ledger. A choice a link
    // carried is not remembered (the URL sync reads it into the scope only).
    let rememberedCommodities = untrack(() => settings.reportCommodities.holdings);
    function chooseCommodities(choice: CommodityChoice): void {
        settings.setReportCommodities("holdings", choice);
        rememberedCommodities = settings.reportCommodities.holdings;
        holdingsScope.setCommodities(choice);
    }
    // Another ledger's choice when the book changes under the page; a
    // reconnect re-reading the same choice keeps a link's (`followRemembered`).
    // A plain `let` latch: the effect must not depend on it.
    $effect(() => {
        const now = settings.reportCommodities.holdings;
        if (now === rememberedCommodities) return;
        const before = rememberedCommodities;
        rememberedCommodities = now;
        untrack(() => {
            const shown = holdingsScope.value.commodities;
            const next = followRemembered(shown, before, now);
            if (next !== shown) holdingsScope.setCommodities(next);
        });
    });
    // Readiness (`holdingsData.view`) is the ENGINE's report, nothing else. It
    // used to also require `journal.txns.length > 0` — a row count from the
    // separate hledger-web feed — so a working engine plus a failing feed spun
    // forever, and so did a legitimately empty journal on a new user's first
    // run (FE-5c). The base commodity's display style comes from the engine's
    // journal metadata, and `styleOf` falls back when it has none.

    // The open tab's own report's: a filter can leave the two tabs holdings in
    // different currencies. The other's stands in until it lands.
    const base = $derived(openData.report?.base ?? report?.base ?? otherReport?.base ?? "$");
    const gainPeriod = $derived(holdingsScope.value.gainPeriod);
    const style = $derived(styleOf(journal.reportStyles, base));
    // In the base unless told otherwise: Update prices can write a price in
    // the stock's own currency (EUR for SAP.DE in a $ book).
    const format = (qty: Dec, commodity: string = base): string =>
        formatAmount({commodity, qty, style: commodity === base ? style : styleOf(journal.reportStyles, commodity)});
    const formatTrendValue = (v: number): string => formatChartValue(v, base, style);
    const formatTrendAxis = (v: number): string => formatCompactChartValue(v, base, style);
    // Buy/sell marker lines: whole units ("Net sold $48,200"); cents say nothing about a move this size.
    const formatTrendWhole = (v: number): string => formatChartValue(v, base, {...style, precision: 0});
    // The scope chooser's options are per-TAB, and each tab's list comes off its
    // OWN report. Neither is derived here: membership turns on the `holdings:`
    // account tag, which the SPA's account declarations (name + type) cannot see,
    // and the engine pins the two lists disjoint.
    //
    // Before a report has loaded there is no honest list, so the bar offers NONE
    // rather than the other tab's set — a chooser listing brokerage accounts as
    // filters for a house is a wrong answer, where an empty one is merely an
    // early one, and it fills in the moment the report lands.
    const accountNames = $derived((holdingsTab.value === "stocks" ? report?.accounts : otherReport?.accounts) ?? []);

    // Display styles for the units the Other tab prints ("1 HOUSE"): the
    // engine's report styles, a map lookup per commodity.
    const formatUnits = $derived(formatUnitsWith((commodity: string) => styleOf(journal.reportStyles, commodity)));

    // The engine reports net-SHORT rows (sold more than was ever bought) so its
    // totals reconcile with the balance sheet, but nobody holds −2 shares, so the
    // table, pie and stat tiles show the real positions only. The totals stay the
    // engine's — never recomputed here — and the note below the table accounts for
    // the difference.
    const positions = $derived(partitionShortPositions(report?.holdings ?? []));
    const hiddenNote = $derived(shortPositionNote(positions.hidden, format));

    // The tiles, pie and chart are in the report's own currency, so they get
    // that currency's rows only; the note says what else is held.
    const inBase = <T extends {currency?: string}>(rows: readonly T[]): T[] => rows.filter((row) => row.currency === undefined || row.currency === base);
    const baseShown = $derived(inBase(positions.shown));
    const otherCurrencies = $derived(report === null ? null : otherCurrenciesNote(report.totalsByCurrency, report.base, format));
    // The same, compact, for the Insights header: it shows while the panel is folded.
    const alsoHeldShort = $derived(report === null ? [] : alsoHeld(report.totalsByCurrency, report.base, format));
    // Banners about the conversion the loaded report was asked for.
    const unconverted = $derived(unconvertedNote(report?.meta?.unpriced, holdingsData.scope?.commodities.showIn ?? null));
    const ratesFromCosts = $derived(fromCostsNote(report?.meta?.fromCosts));
    const otherTabCurrencies = $derived(
        otherReport === null ? null : otherCurrenciesNote(otherReport.totalsByCurrency, otherReport.base, format, "The chart counts")
    );
    const otherTabUnconverted = $derived(unconvertedNote(otherReport?.meta?.unpriced, otherHoldingsData.scope?.commodities.showIn ?? null));
    const otherTabRatesFromCosts = $derived(fromCostsNote(otherReport?.meta?.fromCosts));

    // The stat tiles read the FILTERED report while a holdings filter is set:
    // the engine's own totals over just those holdings, never a sum taken here.
    const filtered = $derived(holdingsData.filtered);
    const filteredShown = $derived(filtered === null ? null : inBase(partitionShortPositions(filtered.holdings).shown));
    // The Value chart's colour is the sign of the period's gain,
    // read from the same report the tiles read. Since basis parity
    // the tiles split it into unrealized and realized, as hledger does; "did
    // the period make money" is their sum, so a sale at a profit — which turns
    // unrealized gain into realized — does not paint the period red. Null (an
    // unknown gain) lets the chart fall back to value first-vs-last.
    const chartGain = $derived.by(() => {
        const totals = (filtered ?? report)?.totals;
        if (totals === undefined || totals.gain === null) return null;
        return toNumber(totals.gain) + (totals.realised === null ? 0 : toNumber(totals.realised));
    });

    // The Holdings dropdown's options: the tab's own report rows, for the same
    // reason the account list is per tab — a symbol is no filter for a house.
    const holdingOptions = $derived<HoldingOption[]>(
        holdingsTab.value === "stocks"
            ? positions.shown.map((h) => ({key: h.symbol, label: h.symbol, detail: h.name === h.symbol ? null : h.name}))
            : (otherReport?.holdings ?? []).map((h) => ({key: h.account, label: h.name, detail: h.account}))
    );
    /** What is chosen NOW — highlighting follows the click, not the reload it starts. */
    const selected = $derived(holdingsScope.value.holdings);
    const selectOne = (key: string): void => holdingsScope.selectHoldings([key]);
    // The reports' filter narrows the rows the dropdown chooses from. A choice
    // it leaves nothing of is dropped, once the rows it left are here.
    $effect(() => {
        const {report: loaded, scope} = openData;
        if (loaded?.filter?.applied !== true || scope?.q !== reportFilter.applied) return;
        const rows = loaded.holdings.map((row) => ("symbol" in row ? row.symbol : row.account));
        if (noneLeft(selected, rows)) untrack(() => holdingsScope.clearHoldings());
    });

    let insightsOpen = $state(true);

    // The per-lot view (`L`, as in hledger-ui), in memory only
    // like the holdings filter. It reads `/api/holdings/lots` for the Stocks
    // scope and its Commodities choice, fetched while it is on.
    let lotsView = $state(false);
    const lotsKey = $derived({url: settings.serverUrl, changes: journal.changes, scope: stockScope});
    function loadLots(): void {
        const {url, scope, changes} = lotsKey;
        if (url === null) return;
        void holdingsLots.load(url, {
            asOf: scope.asOf,
            accounts: [...scope.accounts].join(","),
            mode: scope.mode,
            ...choiceParams(scope.commodities),
            ...reportFilter.param,
            changes,
        });
    }
    $effect(() => {
        void lotsKey;
        if (!lotsView || holdingsTab.value !== "stocks") return;
        untrack(loadLots);
    });

    // "Track lots" (`T`): the `lots:` tag on a commodity's declaration.
    let trackFor = $state<string | null>(null);
    let trackSaving = $state(false);
    let trackError = $state<string | null>(null);
    const canTrack = $derived(editing.canEdit && lotsStatus.value !== null && lotsStatus.value.editable);
    const trackChoices = $derived.by(() => {
        const symbols = positions.shown.map((holding) => holding.symbol);
        for (const tracked of lotsStatus.value?.tracked ?? []) if (!symbols.includes(tracked.commodity)) symbols.push(tracked.commodity);
        if (trackFor !== null && !symbols.includes(trackFor)) symbols.unshift(trackFor);
        return trackFor === null ? symbols : [trackFor, ...symbols.filter((symbol) => symbol !== trackFor)];
    });
    function openTrack(symbol: string | null): void {
        if (!canTrack) return;
        trackError = null;
        trackFor = symbol ?? positions.shown[0]?.symbol ?? lotsStatus.value?.tracked[0]?.commodity ?? null;
    }
    async function saveTrack(commodity: string, method: string | null): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        trackSaving = true;
        trackError = null;
        try {
            await trackLots(url, commodity, method);
            trackFor = null;
            await journal.refresh({force: true});
        } catch (error) {
            trackError = error instanceof Error ? error.message : String(error);
        } finally {
            trackSaving = false;
        }
    }

    registerKeys({
        id: "holdings-page",
        priority: PRIORITY.page,
        bindings: [
            {
                keys: "L",
                label: "Show lots, or holdings",
                group: "Holdings",
                enabled: () => holdingsTab.value === "stocks",
                run: () => (lotsView = !lotsView),
            },
        ],
    });
</script>

<svelte:head><title>Ledgeline — Holdings</title></svelte:head>

<div class="flex flex-col gap-3">
    <ScopeBar
        {accountNames}
        {holdingOptions}
        holdingNoun={holdingsTab.value === "stocks" ? "holdings" : "assets"}
        commodities={commoditiesOffer.offer}
        commoditiesRefusal={commoditiesOffer.refusal}
        onCommodities={chooseCommodities}
        onIntradayToggle={intradayToggled}
    />
    <div class="flex flex-wrap items-center justify-between gap-2">
        <HoldingsTabs bind:tab={holdingsTab.value} />
        {#if holdingsTab.value === "stocks"}
            <UpdatePricesButton {format} />
        {/if}
    </div>

    <!-- The tab strip's switched region, completing the WAI-ARIA tabs pattern:
         every tab's aria-controls points at this id, and aria-labelledby follows
         the ACTIVE tab's id (see HoldingsTabs.svelte), so a reader entering the
         panel hears which tab produced it. Same flex/gap as the parent, so the
         wrapper adds no visual change. -->
    <div id="holdings-panel" role="tabpanel" aria-labelledby="holdings-tab-{holdingsTab.value}" class="flex flex-col gap-3">
        {#if noFigures !== null}
            <FilterNotes filter={noFigures} />
        {:else if holdingsTab.value === "stocks"}
            <!-- Error first — ordered once, inside <AsyncSection>: tested after the data
             branch and gated on `report === null`, it could never fire once a report
             had loaded, so moving the as-of and hitting a 500 kept the OLD date's
             portfolio on screen (FE-5). -->
            <AsyncSection
                view={holdingsData.view}
                value={report}
                error={holdingsData.error}
                testid="holdings-error"
                label="holdings"
                loadingLabel="Loading holdings"
                onRetry={() => void holdingsData.load(settings.serverUrl ?? "", holdingsScope.value)}
            >
                {#snippet children(report)}
                    <FilterNotes filter={report.filter} />
                    {#if positions.shown.length > 0}
                        <section class="collapse-arrow collapse bg-base-200" data-testid="holdings-insights">
                            <input type="checkbox" bind:checked={insightsOpen} aria-label="Toggle holdings insights" />
                            <div class="collapse-title flex min-h-0 flex-wrap items-center justify-between gap-x-2 py-3 pr-10">
                                <h2 class="text-sm font-semibold tracking-tight">Insights</h2>
                                <span class="min-w-0 text-sm">
                                    <span class="mr-1 text-muted">Market value</span>
                                    <span class="font-semibold whitespace-nowrap">{format(report.totals.marketValue)}</span>
                                    {#if alsoHeldShort.length > 0}
                                        <span class="text-muted" data-testid="holdings-also-held" title={otherCurrencies ?? undefined}>
                                            {#each alsoHeldShort as held, i (i)}<span class="whitespace-nowrap"> + {held}</span>{/each}
                                        </span>
                                    {/if}
                                </span>
                            </div>
                            <div class="collapse-content flex flex-col gap-4">
                                {#if otherCurrencies !== null}
                                    <p class="px-1 text-xs text-muted" data-testid="holdings-other-currencies">{otherCurrencies}</p>
                                {/if}
                                <HoldingsStats
                                    totals={(filtered ?? report).totals}
                                    holdings={filteredShown ?? baseShown}
                                    closed={inBase((filtered ?? report).closed)}
                                    {format}
                                    {gainPeriod}
                                />
                                <div class="grid grid-cols-1 items-center gap-4 lg:grid-cols-2">
                                    <div>
                                        <HoldingsPie holdings={baseShown} {format} {selected} onSelect={(symbols) => holdingsScope.selectHoldings(symbols)} />
                                    </div>
                                    <GainersLosers {report} {format} {selected} onSelect={selectOne} />
                                </div>
                                {#if trend !== null}
                                    <StocksTrend
                                        {trend}
                                        scope={holdingsData.scope ?? holdingsScope.value}
                                        serverUrl={settings.serverUrl}
                                        formatValue={formatTrendValue}
                                        formatAxis={formatTrendAxis}
                                        formatFlow={formatTrendWhole}
                                        {liveHint}
                                        gain={chartGain}
                                    />
                                {/if}
                            </div>
                        </section>
                    {/if}

                    {#if unconverted !== null}
                        <div class="alert rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="holdings-unconverted">
                            <span>{unconverted}</span>
                        </div>
                    {/if}
                    {#if ratesFromCosts !== null}
                        <div class="alert rounded-box px-3 py-2 text-sm alert-info" role="status" data-testid="holdings-from-costs">
                            <span>{ratesFromCosts}</span>
                        </div>
                    {/if}

                    {#if report.warnings.length > 0}
                        <div class="alert items-start rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="holdings-warnings">
                            <ul class="list-inside list-disc">
                                {#each report.warnings as warning (warning.symbol + warning.kind)}
                                    <li>{warning.message}</li>
                                {/each}
                            </ul>
                        </div>
                    {/if}

                    {#if lotsView}
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <h2 class="text-sm font-semibold">Lots</h2>
                            <div class="flex items-center gap-2">
                                {#if canTrack}
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs"
                                        onclick={() => openTrack(null)}
                                        title="Track a commodity's lots (T on a holding)"
                                    >
                                        Track lots…
                                    </button>
                                {/if}
                                <button type="button" class="btn btn-xs" aria-pressed="true" onclick={() => (lotsView = false)} title="Back to holdings (L)">
                                    Lots <kbd class="kbd kbd-xs">L</kbd>
                                </button>
                            </div>
                        </div>
                        <!-- Error first (AsyncSection): a failed reload must not leave the
                             previous scope's lots on screen as if they were current. -->
                        <AsyncSection
                            view={holdingsLots.view}
                            value={holdingsLots.value}
                            error={holdingsLots.error}
                            testid="holdings-lots-error"
                            label="the lots"
                            loadingLabel="Loading lots"
                            onRetry={loadLots}
                        >
                            {#snippet children(lots)}
                                <HoldingsLotsTable
                                    report={lots}
                                    styleOf={(commodity) => styleOf(journal.reportStyles, commodity)}
                                    onTrack={canTrack ? (symbol) => openTrack(symbol) : undefined}
                                />
                            {/snippet}
                        </AsyncSection>
                    {:else if positions.shown.length === 0}
                        <div class="card bg-base-200" data-testid="holdings-empty">
                            <div class="card-body items-center py-16 text-center">
                                {#if report.filter === undefined}
                                    <h2 class="card-title">No stock holdings in scope</h2>
                                    <p class="text-muted">
                                        No non-currency commodities are held by the selected accounts as of {report.asOf}. Widen the scope or pick a later date.
                                    </p>
                                {:else}
                                    <h2 class="card-title">No stocks match this filter</h2>
                                    <p class="text-muted">
                                        <code class="[overflow-wrap:anywhere]">{report.filter.query}</code> picks no stock held as of {report.asOf}.
                                    </p>
                                    <!-- A stock typed as a plain word that names some account. The bar offers it where nothing at all matches. -->
                                    {#if report.filter.transactions > 0}
                                        <FilterOffers text={report.filter.query} place="holdings" onUse={(text) => void reportFilter.apply(text)} />
                                    {/if}
                                {/if}
                            </div>
                        </div>
                    {:else}
                        <div class="flex items-center justify-end gap-2">
                            <button
                                type="button"
                                class="btn btn-ghost btn-xs"
                                aria-pressed="false"
                                onclick={() => (lotsView = true)}
                                title="One row per lot, with realised and unrealised gains (L)"
                                data-testid="holdings-lots-toggle"
                            >
                                Lots <kbd class="kbd kbd-xs">L</kbd>
                            </button>
                            <!-- The export is the full engine report, short rows included: a spreadsheet whose rows sum to its own totals. -->
                            <ExportButton
                                run={() => {
                                    const names = filteredNames(
                                        {title: "Holdings", params: `As of ${report.asOf}`, filename: `holdings-${report.asOf}.xlsx`},
                                        report.filter?.query
                                    );
                                    return exportHoldingsXlsx(report, names, names.filename);
                                }}
                            />
                        </div>
                        <HoldingsTable
                            holdings={positions.shown}
                            totals={report.totals}
                            byCurrency={report.totalsByCurrency}
                            {format}
                            {gainPeriod}
                            {selected}
                            onSelect={selectOne}
                            onTrack={canTrack ? (symbol) => openTrack(symbol) : undefined}
                            methodOf={(symbol) => trackedMethod(lotsStatus.value, symbol)}
                        />
                    {/if}
                    <!-- Why the visible rows do not add up to the totals row above them. -->
                    {#if hiddenNote !== null}
                        <p class="px-1 text-xs text-muted" data-testid="holdings-hidden-note">{hiddenNote}</p>
                    {/if}
                {/snippet}
            </AsyncSection>
        {:else}
            <!-- Same tri-state, same shared chain, its own testid — see the FE-5 note above. -->
            <AsyncSection
                view={otherHoldingsData.view}
                value={otherReport}
                error={otherHoldingsData.error}
                testid="other-holdings-error"
                label="other holdings"
                loadingLabel="Loading other holdings"
                onRetry={() => void otherHoldingsData.load(settings.serverUrl ?? "", holdingsScope.value)}
            >
                {#snippet children(report)}
                    <FilterNotes filter={report.filter} />
                    {#if report.holdings.length > 0}
                        <!-- Chart ABOVE the table, matching Stocks. The two tabs sit one
                         click apart under one scope bar, so a reader moving between
                         them should not find the same two panels in the opposite
                         order. HoldingsTrend itself is unchanged: the Other series is
                         the stock series' wire shape byte for byte, which is exactly
                         why the engine reuses it. -->
                        {#if otherTabCurrencies !== null}
                            <p class="px-1 text-xs text-muted" data-testid="other-holdings-other-currencies">{otherTabCurrencies}</p>
                        {/if}
                        {#if otherTrend !== null}
                            <!-- Coloured by its direction, like Stocks. -->
                            <HoldingsTrend
                                trend={otherTrend}
                                period={otherHoldingsData.scope?.gainPeriod ?? gainPeriod}
                                formatValue={formatTrendValue}
                                formatAxis={formatTrendAxis}
                                formatFlow={formatTrendWhole}
                                {liveHint}
                            />
                        {/if}
                        <OtherHoldingsTable
                            holdings={report.holdings}
                            totals={report.totals}
                            byCurrency={report.totalsByCurrency}
                            base={report.base}
                            {format}
                            {formatUnits}
                            {gainPeriod}
                            {selected}
                            onSelect={selectOne}
                        />
                    {/if}

                    <!-- Below the table, not above it: an unpriced asset is a row that
                     contributes to no total, so the warning explains the em-dashes
                     the reader has just looked at. -->
                    {#if otherTabUnconverted !== null}
                        <div class="alert rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="other-holdings-unconverted">
                            <span>{otherTabUnconverted}</span>
                        </div>
                    {/if}
                    {#if otherTabRatesFromCosts !== null}
                        <div class="alert rounded-box px-3 py-2 text-sm alert-info" role="status" data-testid="other-holdings-from-costs">
                            <span>{otherTabRatesFromCosts}</span>
                        </div>
                    {/if}
                    {#if report.warnings.length > 0}
                        <div class="alert items-start rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="other-holdings-warnings">
                            <ul class="list-inside list-disc">
                                {#each report.warnings as warning (warning.account + warning.kind)}
                                    <li>{warning.message}</li>
                                {/each}
                            </ul>
                        </div>
                    {/if}

                    {#if report.holdings.length === 0}
                        <div class="card bg-base-200" data-testid="other-holdings-empty">
                            <div class="card-body items-center py-16 text-center">
                                {#if report.filter === undefined}
                                    <h2 class="card-title">No other holdings in scope</h2>
                                    <p class="text-muted">
                                        No non-stock, non-cash assets are held by the selected accounts as of {report.asOf}. Tag an account
                                        <code class="text-base-content/80">holdings: other</code> to list it here, or widen the scope.
                                    </p>
                                {:else}
                                    <h2 class="card-title">No other holdings match this filter</h2>
                                    <p class="text-muted">
                                        <code class="[overflow-wrap:anywhere]">{report.filter.query}</code> picks none held as of {report.asOf}.
                                    </p>
                                {/if}
                            </div>
                        </div>
                    {/if}
                {/snippet}
            </AsyncSection>
        {/if}
    </div>
</div>

{#if trackFor !== null}
    <TrackLotsDialog
        commodities={trackChoices}
        commodity={trackFor}
        methodOf={(symbol) => trackedMethod(lotsStatus.value, symbol)}
        methods={lotsStatus.value?.methods ?? ["FIFO"]}
        saving={trackSaving}
        error={trackError}
        onSave={(commodity, method) => void saveTrack(commodity, method)}
        onCancel={() => (trackFor = null)}
    />
{/if}

<ErrorToast message={journal.status === "error" ? journal.error : null} onRetry={() => void journal.refresh({force: true})} />
