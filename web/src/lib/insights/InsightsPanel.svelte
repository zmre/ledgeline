<!-- Insights panel: collapsible box at the top of the journal view.
     Two views behind a tab strip, and the whole box still closes:

       Activity (default) — the period P&L for the FILTERED view, from the
         engine's journal summary (`journalView.summary`, which +page.svelte
         keeps in step with the filter) and its chart route.
       Balances — cash and short-term liabilities as of today, from the WHOLE
         journal and ignoring the filter bar entirely (see BalancesView for why).
         While an account is pinned, its balance line over the filter's DATE
         range takes the pie's place.

     From `md` it is built to be short, so transactions show under it: every
     control sits in the header line, the figures stand in a column beside the
     chart, and the chart is `--ll-insights-body` tall, a fifth of the window
     within limits. Below `md` all of it stacks.

     Collapsed state persists in settings.insightsOpen and the active tab in
     settings.insightsTab; the header row stays visible with the active view's
     headline figure even when collapsed.

     The Commodities control (`C`) is Home's own choice, remembered like each
     report's (`settings.reportCommodities.home`) and shared by both views. As
     recorded, the default, Activity reads the journal view's summary as it
     always did. Under a choice it reads Home's own (`homeSummary`), so the
     journal's footer and rows stay as recorded; Balances asks for the choice
     too. Either way, what no price reaches is named under the control. A book
     in one commodity never sees the control. -->
<script lang="ts">
    import {untrack} from "svelte";
    import ChoiceNotKept from "#lib/components/ChoiceNotKept.svelte";
    import CommoditiesControl from "#lib/components/CommoditiesControl.svelte";
    import {choiceOffer, commodityQuery, isAsRecorded, type CommodityChoice, type CommodityQuery} from "#lib/components/commodityChoice.js";
    import {formatAmount} from "#lib/domain/money.js";
    import {registerNativeActions} from "#ui/native/bridge.svelte.js";
    import {commodityName, DEFAULT_AMOUNT_STYLE, EM_DASH, shownSign, ZERO} from "#lib/format/amounts.js";
    import {signClass} from "#lib/format/sign.js";
    import {today} from "#lib/reports/periods.js";
    import {cashBalances} from "#lib/stores/cashBalances.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {filters} from "#lib/stores/filters.svelte.js";
    import {homeSummary, homeSummaryKey, type HomeSummaryQuery} from "#lib/stores/homeSummary.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {running} from "#lib/stores/running.svelte.js";
    import {runningSeries} from "#lib/stores/runningSeries.svelte.js";
    import {settings, type InsightsTab} from "#lib/stores/settings.svelte.js";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";
    import {belowMd} from "#ui/ui/appWidth.svelte.js";
    import BalancesView from "./BalancesView.svelte";
    import BigNumbers from "./BigNumbers.svelte";
    import ChartControls from "./ChartControls.svelte";
    import {ChartScope} from "./chartScope.svelte.js";
    import ChartWidget from "./ChartWidget.svelte";
    import DepthSlider from "./DepthSlider.svelte";
    import {leadOf} from "./series";

    const TABS: {id: InsightsTab; label: string}[] = [
        {id: "activity", label: "Activity"},
        {id: "balances", label: "Balances"},
    ];

    // Home's Commodities choice, and what the engine is asked for under it:
    // null as recorded, so those requests name none.
    const choice = $derived(settings.reportCommodities.home);
    const converting = $derived(!isAsRecorded(choice));
    const commodity = $derived<CommodityQuery | null>(converting ? commodityQuery(choice) : null);
    const choose = (next: CommodityChoice): void => settings.setReportCommodities("home", next);
    const sameCommodity = (a: CommodityQuery | null | undefined, b: CommodityQuery | null): boolean => JSON.stringify(a ?? null) === JSON.stringify(b);

    // Under a choice, Activity's own summary for the journal view's filter,
    // asked again only when the question changes (not on a pin or a scroll),
    // and read only for the question it answers.
    const homeQuery = $derived.by<HomeSummaryQuery | null>(() => {
        const target = journalView.query;
        return target === null || commodity === null ? null : {generation: target.generation, filter: target.filter, commodity};
    });
    const homeKey = $derived(homeQuery === null ? null : homeSummaryKey(homeQuery));
    $effect(() => {
        const key = homeKey;
        const serverUrl = settings.serverUrl;
        if (key === null || serverUrl === null || settings.insightsTab !== "activity") return;
        const query = untrack(() => homeQuery);
        if (query !== null) void homeSummary.load(serverUrl, query);
    });
    const homeAnswer = $derived(homeKey !== null && homeSummary.query !== null && homeSummaryKey(homeSummary.query) === homeKey ? homeSummary.value : null);
    const homeError = $derived(homeKey !== null && homeAnswer === null && homeSummary.status === "error" ? homeSummary.error : null);

    // The filtered view's figures; null while the first answer for a new
    // filter is in flight. Sign conventions are the engine's, detected over the
    // whole journal so they hold still as the filter moves.
    const summary = $derived(converting ? homeAnswer : journalView.summary);
    const primary = $derived(leadOf(summary));
    /** Why the figures on screen are missing, or older than the journal. A choice's own failure is `homeError`. */
    const summaryError = $derived(converting ? null : journalView.summaryError);

    // The Balances view's data: the engine's answer for the whole journal as of
    // today, refetched whenever the journal generation moves (an edit, a file
    // change). Fetched only while that tab is the active one — it is the only
    // reader, and the collapsed header shows the ACTIVE tab's figure.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        if (serverUrl === null || generation === null || settings.insightsTab !== "balances") return;
        void cashBalances.load(serverUrl, {asOf: today(), generation, commodity});
    });
    // The held answer, while it answers this choice: one for another choice
    // would read under the wrong label (an older edit's is fine meanwhile).
    const balancesView = $derived(sameCommodity(cashBalances.query?.commodity, commodity) ? cashBalances.value : null);

    // What the control offers, and what no price reached: the active view's.
    // While Activity's answer for a choice loads, its last block (or the
    // journal view's) keeps the control up, so it never flickers away; on
    // Balances, a refused choice keeps it up too (`choiceOffer`).
    const balancesOffer = $derived(choiceOffer(cashBalances.value?.commodityOptions, cashBalances.status, cashBalances.error));
    const offer = $derived(
        settings.insightsTab === "balances"
            ? balancesOffer.offer
            : ((converting ? homeSummary.value?.commodityOptions : undefined) ?? journalView.summary?.commodityOptions ?? null)
    );
    const meta = $derived(converting ? (settings.insightsTab === "balances" ? balancesView?.meta : summary?.meta) : undefined);

    // The pinned account's balance line: the same rule, narrowed further — only
    // while the box is OPEN on Balances with a pin set, since nothing else (not
    // the collapsed header) reads it. Keyed on primitives so typing in the
    // search box, or changing the account filter, does not refetch a line that
    // depends on neither. An account the engine refused (a stale `bal=` link)
    // is not asked about again; the pin chip already says why.
    const pinAccount = $derived(filters.value.pin?.account ?? null);
    const pinCommodity = $derived(filters.value.pin?.commodity ?? null);
    const rangeFrom = $derived(filters.value.from);
    const rangeTo = $derived(filters.value.to);
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        const account = pinAccount;
        if (serverUrl === null || generation === null || account === null) return;
        if (!settings.insightsOpen || settings.insightsTab !== "balances" || running.refused(account)) return;
        void runningSeries.load(serverUrl, {account, commodity: pinCommodity, from: rangeFrom, to: rangeTo, today: today(), generation});
    });
    // A refused account is never asked about, so say so rather than spin.
    const trendError = $derived(
        pinAccount !== null && running.refused(pinAccount)
            ? new Error("it is not in this journal")
            : runningSeries.status === "error"
              ? runningSeries.error
              : null
    );

    // The collapsed header's figure follows the active tab, because that is the
    // one number worth a scan for whichever view you left it on.
    const headline = $derived.by(() => {
        if (settings.insightsTab === "activity") {
            if (summary === null) return {label: "Net", sign: 0, text: homeError !== null || summaryError !== null ? EM_DASH : "…"};
            const qty = primary?.net ?? ZERO;
            const style = primary?.style ?? DEFAULT_AMOUNT_STYLE;
            return {
                label: "Net",
                sign: shownSign(qty, style),
                text: formatAmount({commodity: primary?.commodity ?? journal.dominantCommodity, qty, style}),
            };
        }
        const balances = balancesView?.summaries[0];
        if (balances === undefined)
            return {
                label: "Net cash",
                sign: 0,
                text:
                    balancesView === null
                        ? "…"
                        : formatAmount({commodity: primary?.commodity ?? journal.dominantCommodity, qty: ZERO, style: DEFAULT_AMOUNT_STYLE}),
            };
        const {commodity: held, net, style} = balances;
        return {label: "Net cash", sign: shownSign(net, style), text: formatAmount({commodity: held, qty: net, style})};
    });

    // Default depth matches the reports page (defaultReportParams().depth). The
    // slider is bound to this same `depth` the chart consumes, so the bar and the
    // chart never drift.
    let depth = $state(2);
    const max = $derived(summary?.maxDepth ?? 1);

    /** What the Activity chart shows, for its controls and the chart alike. */
    const scope = new ChartScope(() => summary);
    /** The controls in the header line and the figures beside the chart; stacked below `md`. */
    const wide = $derived(!belowMd());
    /** Whether Activity has its chart up: a failure in its place has nothing for the chart's controls to change. */
    const charted = $derived(settings.insightsTab === "activity" && homeError === null && (summaryError === null || summary !== null));

    // The collapse toggle, as an iOS app menu action.
    registerNativeActions(
        () => [
            {
                id: "insights",
                label: settings.insightsOpen ? "Hide insights" : "Show insights",
                icon: "chart.pie",
                run: () => (settings.insightsOpen = !settings.insightsOpen),
            },
        ],
        {order: 10}
    );
</script>

{#snippet views()}
    <div role="tablist" class="tabs-box tabs w-fit tabs-xs">
        {#each TABS as tab (tab.id)}
            <button
                type="button"
                role="tab"
                class="tab {settings.insightsTab === tab.id ? 'tab-active' : ''}"
                aria-selected={settings.insightsTab === tab.id}
                onclick={() => (settings.insightsTab = tab.id)}
            >
                {tab.label}
            </button>
        {/each}
    </div>
    <CommoditiesControl
        {offer}
        {choice}
        onChoose={choose}
        openKey="C"
        keyGroup="Journal"
        testid="insights-commodities"
        compact={wide}
        refusal={settings.insightsTab === "balances" ? balancesOffer.refusal : choiceOffer(null, "error", homeError).refusal}
    />
{/snippet}

{#snippet chart()}
    <ChartWidget {summary} {scope} {depth} conversion={commodity} drawHint={(offer?.showIn.length ?? 0) > 0} />
{/snippet}

{#snippet depthSlider(inline: boolean)}
    <!-- Keyed on max: the slider can mount while the summary is still loading (max=1),
         and the browser clamps the input's value to that max without updating the
         bound state; remounting once the real max arrives re-applies `depth`
         (same guard as reports/ui/ReportControls.svelte). -->
    {#key max}
        <DepthSlider bind:depth {max} {inline} />
    {/key}
{/snippet}

<!-- Above the table's sticky header (z-10), which the Commodities menu hangs over,
     and under the filter bar's menus (z-20): the box is a stacking context. -->
<section class="collapse-arrow collapse z-[15] bg-base-200" data-testid="insights-panel">
    <input
        type="checkbox"
        checked={settings.insightsOpen}
        onchange={(e) => (settings.insightsOpen = e.currentTarget.checked)}
        aria-label="Toggle insights panel"
    />
    <div class={["collapse-title flex min-h-0 items-center gap-x-4 pr-10", wide && settings.insightsOpen ? "py-2" : "py-3"]}>
        <h2 class="text-sm font-semibold tracking-tight">Insights</h2>
        <!-- daisyUI's collapse lays its checkbox (z-1) over the whole title, so a
             control here sits above it. Only the controls do: a click between
             them still opens and closes the box. -->
        {#if wide && settings.insightsOpen}
            <div
                class="pointer-events-none relative z-[2] flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 gap-y-1 *:pointer-events-auto"
                data-testid="insights-controls"
            >
                {@render views()}
                {#if charted}
                    <span class="mx-1 h-4 border-l border-base-content/15" aria-hidden="true"></span>
                    <ChartControls {scope} />
                    {#if scope.byAccount}<div class="ml-1">{@render depthSlider(true)}</div>{/if}
                {/if}
            </div>
        {/if}
        <span class="ml-auto shrink-0 text-sm">
            <span class="mr-1 text-muted">{headline.label}</span>
            <span class="font-semibold {signClass(headline.sign)}">{headline.text}</span>
        </span>
    </div>
    <!-- `{#if settings.insightsOpen}` because daisyUI's `collapse` is CSS ONLY:
         collapsing sets the content's height, it does not unmount anything. A
         collapsed panel therefore went on mounting BigNumbers and ChartWidget
         and recomputing both on every filter change — ~250 ms of whole-journal
         passes at 150k transactions, for a panel the user had deliberately shut.
         `max` is guarded with them because `maxAccountDepth` is another full
         pass and only the slider reads it.

         The headline stays outside the guard on purpose: showing the active
         view's figure while collapsed is the point of collapsing rather than
         hiding. -->
    <div class={["collapse-content flex flex-col [--ll-insights-body:clamp(9.5rem,20dvh,16rem)]", wide ? "gap-2" : "gap-4"]}>
        {#if settings.insightsOpen}
            {#if !wide}
                <div class="flex flex-wrap items-center gap-2">{@render views()}</div>
            {/if}
            <ChoiceNotKept />
            {#if meta !== undefined && meta.unpriced.length > 0}
                <p class="text-xs text-muted" data-testid="insights-unpriced">
                    No price reaches {meta.unpriced.map(commodityName).join(", ")}, so {meta.unpriced.length === 1 ? "it stays" : "they stay"} as recorded.
                </p>
            {/if}
            {#if meta !== undefined && meta.fromCosts.length > 0}
                <p class="text-xs text-muted" data-testid="insights-from-costs">
                    Valued from a purchase price, for want of a market one:
                    {meta.fromCosts.map((entry) => `${commodityName(entry.commodity)} in ${commodityName(entry.target)}, paid ${entry.date}`).join("; ")}.
                </p>
            {/if}
            {#if settings.insightsTab === "activity" && summary?.asRecorded !== undefined}
                <p class="text-xs text-muted" data-testid="insights-as-recorded">{summary.asRecorded}</p>
            {/if}
            {#if settings.insightsTab === "balances" && filters.value.within !== undefined}
                <p class="text-xs text-muted" data-testid="insights-balances-whole">
                    Balances are for all of your books, not just <code>{filters.value.within}</code>.
                </p>
            {/if}
            {#if settings.insightsTab === "balances"}
                {#if balancesView !== null}
                    <BalancesView view={balancesView} trend={runningSeries.value} {trendError} />
                {:else if cashBalances.status === "error"}
                    <p class="py-6 text-center text-sm text-error-text">Couldn't load balances: {cashBalances.error?.message ?? "unknown error"}</p>
                {:else}
                    <div class="flex justify-center py-6" aria-label="Loading balances"><span class="loading loading-spinner"></span></div>
                {/if}
            {:else if homeError !== null}
                <p class="py-6 text-center text-sm text-error-text" data-testid="insights-commodities-error">
                    Couldn't show this view that way: {homeError.message}
                </p>
            {:else if summaryError !== null && summary === null}
                <div class="alert flex flex-col items-start gap-2 rounded-box px-3 py-3 text-sm alert-error" role="alert" data-testid="insights-summary-error">
                    <span>Couldn't load these figures: {summaryError}</span>
                    <button type="button" class="btn btn-sm" onclick={() => journalView.retry()}>Retry</button>
                </div>
            {:else}
                {#if summaryError !== null}
                    <RefreshFailed error={new Error(summaryError)} onRetry={() => journalView.retry()} />
                {/if}
                {#if wide}
                    <div class="flex min-h-(--ll-insights-body) gap-6">
                        <BigNumbers {summary} column />
                        <div class="flex min-w-0 flex-1 items-center">{@render chart()}</div>
                    </div>
                {:else}
                    <BigNumbers {summary} />
                    <div>
                        <div class="mb-2 flex flex-wrap items-center gap-2"><ChartControls {scope} /></div>
                        {@render chart()}
                    </div>
                    {#if scope.byAccount}{@render depthSlider(false)}{/if}
                {/if}
            {/if}
        {/if}
    </div>
</section>
