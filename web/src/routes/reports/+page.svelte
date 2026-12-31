<script lang="ts">
    // Reports route (now native): tabbed bs/is/cf/nw tables fetched from
    // the ledgeline-engine /api/reports/{tab} endpoints and decoded into the
    // existing domain types, rendered by the unchanged ReportTable. Every
    // control change refetches (keyed on the active tab's params); the last good
    // report stays visible across a refetch. Tab + controls still live in the
    // URL (parsed once on mount, mirrored back with debounced replaceState).
    // Display styles come from the engine's journal metadata (`/api/journal`
    // reportStyles), fetched in parallel with the report.
    import {onMount, untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import {
        exportAccountReportXlsx,
        exportBalanceSheetXlsx,
        exportCashFlowXlsx,
        exportIncomeStatementXlsx,
        exportSaasXlsx,
        exportXlsx,
    } from "#lib/export/xlsx.js";
    import AccountReportControls from "#lib/reports/ui/AccountReportControls.svelte";
    import AccountReportView from "#lib/reports/ui/AccountReportView.svelte";
    import AccountMetricsChart from "#lib/reports/ui/AccountMetricsChart.svelte";
    import ChoiceNotKept from "#lib/components/ChoiceNotKept.svelte";
    import Refreshing from "#lib/components/Refreshing.svelte";
    import {chartCommodity} from "#lib/reports/ui/accountMetrics.js";
    import {filterAccountReport} from "#lib/reports/ui/accountReportRows.js";
    import {choiceNote, choiceOffer, commodityQuery, offersChoice, shownChoice, type CommodityChoice} from "#lib/components/commodityChoice.js";
    import {commodityName} from "#lib/format/amounts.js";
    import InsightsDashboard from "#lib/reports/ui/insights/InsightsDashboard.svelte";
    import BalanceSheetView from "#lib/reports/ui/BalanceSheetView.svelte";
    import CashFlowChart from "#lib/reports/ui/CashFlowChart.svelte";
    import CashFlowStatementView from "#lib/reports/ui/CashFlowStatementView.svelte";
    import ExportButton from "#ui/components/ExportButton.svelte";
    import IncomeStatementView from "#lib/reports/ui/IncomeStatementView.svelte";
    import NetWorthChart from "#lib/reports/ui/NetWorthChart.svelte";
    import ReportControls from "#lib/reports/ui/ReportControls.svelte";
    import ReportTable from "#lib/reports/ui/ReportTable.svelte";
    import ReportTabs from "#lib/reports/ui/ReportTabs.svelte";
    import CustomReportPanel from "#lib/reports/ui/custom/CustomReportPanel.svelte";
    import CustomExport from "#lib/reports/ui/custom/CustomExport.svelte";
    import SubscriptionsPanel from "#lib/reports/ui/subscriptions/SubscriptionsPanel.svelte";
    import {filteredNames} from "#lib/export/filtered.js";
    import FilterNotes from "#lib/filters/FilterNotes.svelte";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {createEndSync} from "#lib/reports/ui/endSync.js";
    import {
        budgetRedirect,
        bsMultiPeriod,
        confDepthDefault,
        confIsDepth,
        defaultReportParams,
        followRememberedChoices,
        hasCommodityChoice,
        INTERVAL_LABELS,
        paramsToSearch,
        searchNamesDepth,
        searchToParams,
        TAB_DEFAULTS,
        TAB_LABELS,
        type CommodityTab,
        type ReportParams,
        type ReportTab,
    } from "#lib/reports/ui/params.js";
    import type {Filtered} from "#lib/filters/types.js";
    import type {AccountReport, ReportCommodities} from "#lib/reports/types.js";
    import type {FlowsPanel} from "#lib/reports/ui/sankeyModel.js";
    import {reportsEnd} from "#lib/stores/reportsEnd.js";
    import {customReport} from "#lib/stores/customReport.svelte.js";
    import {fetchSaasDetail, saas} from "#lib/stores/saas.svelte.js";
    import {exportsStartup} from "#lib/reports/ui/insights/startup.js";
    import {today} from "#lib/reports/periods.js";
    import {flows, loadFlowsWhenWatched, sameFlowsQuery} from "#lib/stores/flows.svelte.js";
    import {dataView} from "#lib/stores/loadState.js";
    import {buildReportQuery, reports, sameReportQuery, type AnyReport} from "#lib/stores/reports.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {loadJournalWhenReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {searchMirror} from "#lib/url/searchSync.js";
    import {hledgerConf, hledgerConfStore} from "#lib/settings/hledgerConfStore.svelte.js";

    /**
     * The defaults, with each tab's remembered Commodities choice. The
     * layout holds the page until the preferences are read, so they are
     * this ledger's.
     */
    const startingParams = (): ReportParams => ({...defaultReportParams(), commodities: settings.reportCommodities});

    let params = $state<ReportParams>(startingParams());
    let restored = $state(false);
    // The Accounts tab's chosen accounts and closed rows. Held here, not in the
    // view: AsyncSection unmounts the view on every refetch.
    let accountFilter = $state<ReadonlySet<string>>(new Set());
    let accountsCollapsed = $state<ReadonlySet<string>>(new Set());
    let activeTab: ReportTab = defaultReportParams().tab;
    // One end date across the tabs, for the session (see endSync.ts).
    const endSync = createEndSync(reportsEnd);

    // Restore params from the URL exactly once, at startup.
    onMount(() => {
        const search = window.location.search;
        // Budget used to be a tab here and is its own route now, so a bookmark
        // still naming it is forwarded rather than quietly landing on Insights.
        // `replaceState` because the old URL is not a place to go Back to.
        const forward = budgetRedirect(search);
        if (forward !== null) {
            // eslint-disable-next-line svelte/no-navigation-without-resolve -- resolve("/budget") IS the route id; the query string is appended
            void goto(`${resolve("budget")}${forward}`, {replace: true});
            return;
        }
        // A link's Commodities choice wins for its tab; the other tabs keep
        // the remembered ones.
        if (search !== "") Object.assign(params, searchToParams(search, startingParams()));
        if (searchNamesDepth(search)) depthChosen.add(params.tab);
        activeTab = params.tab; // the restored/initial tab keeps its (URL or default) interval/count
        // A URL end wins (and is remembered); otherwise the session's end applies.
        Object.assign(params, endSync.restore(params, search));
        restored = true;
        return () => mirror.stop();
    });

    // Each tab seeds its own defaults on activation (the P&L opens on Total,
    // cash flow monthly, net worth yearly/5, the balance sheet on its single date).
    $effect(() => {
        const tab = params.tab;
        if (!restored || tab === activeTab) return;
        activeTab = tab;
        const d = TAB_DEFAULTS[tab];
        params.interval = d.interval;
        params.count = d.count;
    });

    // hledger.conf's `--depth`: read once per server and
    // journal generation — a config write republishes, so `changes` moves.
    const confKey = $derived(`${settings.serverNonce}|${journal.changes}`);
    $effect(() => {
        const url = settings.serverUrl;
        if (url !== null) void hledgerConfStore.ensure(url, confKey);
    });
    const conf = $derived(hledgerConf.value);

    // Cash Flow, Net Worth and Accounts take the config's depth as their control's
    // default — once per tab and config revision, so it never fights a depth
    // the user then picks, and switching tabs back and forth leaves it alone.
    //
    // The tabs whose depth was chosen before the file's was known: by a URL
    // `depth=`, or on the slider while the file was loading. Each wins over the
    // first seed.
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a latch: the effect must not depend on it
    const depthChosen = new Set<ReportTab>();
    function chooseDepth(tab: ReportTab): void {
        if (conf === null) depthChosen.add(tab);
    }
    // Every tab|revision already seeded, not just the
    // last one — a single latch re-seeded on each return to the tab.
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a latch: the effect must not depend on it
    const confApplied = new Set<string>();
    $effect(() => {
        const tab = params.tab;
        // The P&L's own depth is seeded below.
        if (!restored || conf === null || tab === "is") return;
        const key = `${tab}|${conf.handle ?? ""}|${conf.revision}`;
        if (confApplied.has(key)) return;
        confApplied.add(key);
        if (depthChosen.delete(tab)) return;
        const depth = confDepthDefault(tab, conf.effectiveDepth);
        if (depth !== null) params.depth = depth;
    });

    // `[incomestatement] --depth` seeds the P&L's own
    // depth once per config revision — not per tab activation, so switching
    // away and back never undoes a depth the user picked.
    let isConfApplied: string | null = null;
    $effect(() => {
        if (!restored || conf === null) return;
        const key = `${conf.handle ?? ""}|${conf.revision}`;
        if (key === isConfApplied) return;
        isConfApplied = key;
        if (depthChosen.delete("is")) return;
        const depth = confIsDepth(conf.effectiveDepth);
        if (depth !== null) params.isDepth = depth;
    });

    // The shared end date: remember the active tab's end when the user moves
    // it, and move a newly opened tab to the remembered one. `observe` reads
    // the params it needs, so this re-runs on a tab switch and on an end edit;
    // the run its own write causes finds nothing left to do.
    $effect(() => {
        if (!restored) return;
        Object.assign(params, endSync.observe(params));
    });

    // Mirror params → URL, debounced, replaceState (no history entries, no loops).
    // Reading `params` before the `restored` guard is deliberate: the effect has
    // to depend on them even on the run where it declines to write.
    const mirror = searchMirror();
    $effect(() => {
        const search = reportFilter.inSearch(paramsToSearch(params));
        if (!restored) return;
        mirror.write(search);
    });

    // Remember a Commodities choice, per tab and ledger. Only a choice made
    // in the control is remembered, never one a link carried.
    let rememberedCommodities = untrack(() => settings.reportCommodities);
    function chooseCommodities(tab: CommodityTab, choice: CommodityChoice): void {
        settings.setReportCommodities(tab, choice);
        rememberedCommodities = settings.reportCommodities;
    }
    /** Insights' and Subscriptions' own controls: the choice into `params` (so the URL), then remembered. */
    function chooseInPanel(tab: "insights" | "subs", choice: CommodityChoice): void {
        params.commodities = {...params.commodities, [tab]: choice};
        chooseCommodities(tab, choice);
    }
    // Another ledger's choices when the book changes under the page, view by
    // view (`followRememberedChoices`): a reconnect re-reads the same choices,
    // and must not take a link's choice off the tab it opened. A plain `let`
    // latch: the effect must not depend on it.
    $effect(() => {
        const now = settings.reportCommodities;
        if (now === rememberedCommodities) return;
        const before = rememberedCommodities;
        rememberedCommodities = now;
        const shown = untrack(() => params.commodities);
        const next = followRememberedChoices(shown, before, now);
        if (next !== shown) params.commodities = next;
    });

    // Load the journal once a server URL is configured (styles + max depth only — the report itself is native).
    loadJournalWhenReady();

    // Tabs that own their data + controls: they load from their own stores, so the
    // shared reports store, the controls bar, and the export button all sit out.
    const SELF_HOSTED: ReportTab[] = ["insights", "subs", "custom"];
    const selfHosted = $derived(SELF_HOSTED.includes(params.tab));

    // Fetch the native report whenever the active tab's query changes, the server
    // is first configured, or the user reconnects. The nonce is in the key
    // because a reconnect usually leaves the URL identical (the engine restarted
    // on the same port), and keying on the URL alone meant this page never
    // retried after one (FE-5d). `journal.changes` is in it so a refresh or a
    // change on disk redraws the report on screen.
    const reportQuery = $derived({...buildReportQuery(params), ...reportFilter.param});
    const loadKey = $derived({url: settings.serverUrl, nonce: settings.serverNonce, changes: journal.changes, query: reportQuery});
    $effect(() => {
        const {url, query} = loadKey;
        if (url !== null && !selfHosted) void reports.load(url, query);
    });

    // Display styles are a nicety, never a gate (FE-5c): an empty map before the
    // journal round lands is fine, because `formatTotals` falls back per
    // commodity. The engine computes them (`/api/journal` reportStyles).
    const styles = $derived(journal.reportStyles);
    const journalMaxDepth = $derived(journal.accountNames.reduce((max, name) => Math.max(max, name.split(":").length), 1));
    // The P&L and Cash Flow sliders top out at the deepest
    // account in the report itself (the engine's `maxDepth`), not the journal's
    // deepest, which the statement may never list. Read off the last report
    // the store holds, so a refetch mid-drag does not resize (remount) it.
    const maxDepth = $derived.by(() => {
        const held = reports.report;
        if (held === null || !("kind" in held)) return journalMaxDepth;
        if (params.tab === "is" && held.kind === "incomeStatement") return Math.max(held.maxDepth, 1);
        if (params.tab === "cf" && held.kind === "cashFlow") return held.maxDepth;
        return journalMaxDepth;
    });

    const report = $derived(reports.report);

    /**
     * What the HELD Accounts report was shown in, read off the held query
     * rather than the controls: while a refetch is in flight the report on
     * screen keeps being read in its own commodity.
     */
    const accountsShownIn = $derived.by(() => {
        const held = reports.query;
        return held?.tab === "accounts" ? (held.valueIn ?? reports.report?.mainMoney ?? null) : null;
    });

    /**
     * The Accounts report as the table shows it: narrowed to the chosen
     * accounts (the engine already applied the Commodities choice). The chart
     * and the workbook read this too, so all three agree.
     */
    function accountsShown(current: AccountReport): AccountReport {
        return filterAccountReport(current, accountFilter);
    }

    /** The export's note on the commodities it is in: ", in $, without TOK"; nothing when As recorded, or for books in one commodity. */
    function commodityNote(): string {
        if (!hasCommodityChoice(params.tab)) return "";
        const choice = params.commodities[params.tab];
        if (choice === null && !offersChoice(offeredCommodities)) return "";
        const note = choiceNote(shownChoice(choice, mainMoney));
        return note === "" ? "" : `, ${note}`;
    }

    // `bs`/`is` are both SectionedReport and `cf`/`nw` are both PeriodReport, so
    // shape alone cannot say which tab a report belongs to — which is how a
    // balance sheet came to be rendered, and exported, under the P&L's label
    // (FE-1). The store tags each report with the query it came from; nothing is
    // shown unless that tag names the tab now being viewed. This is the one
    // surface that needs `dataView`'s third argument, so it calls it directly
    // rather than taking the resource's own `view`.
    const loadedTab = $derived(reports.query?.tab ?? null);
    const view = $derived(dataView(reports.status, report !== null, loadedTab === params.tab));
    const shown = $derived(view === "data" ? report : null);

    /**
     * What the Commodities control offers: the held report's block, when it
     * is the active tab's. Held through a refetch, so the control stays put
     * while a choice is being applied.
     */
    const offeredCommodities = $derived.by((): ReportCommodities | null => {
        if (report === null || loadedTab !== params.tab || !("commodities" in report)) return null;
        return report.commodities ?? null;
    });
    /** What the held report is in when its choice was left to the engine: the books' main money. */
    const mainMoney = $derived(loadedTab === params.tab ? (report?.mainMoney ?? null) : null);
    /** …and while the engine refuses the tab's choice, still offered, saying why, so it can be changed back. */
    const commodityOffer = $derived(choiceOffer(offeredCommodities, reports.status, reports.error));

    /**
     * The two Sankey diagrams above the P&L's boxes.
     *
     * Fetched only on the `is` tab, and shown only alongside a statement
     * answering the SAME window: the same FE-1 discipline `exportable` applies
     * to the workbook, for the same reason. The graphs decompose the very
     * figures in the boxes below them, so a diagram drawn for June under a
     * statement reading December is not stale, it is wrong.
     */
    // The P&L's Commodities choice applies to its diagrams too.
    const flowsQuery = $derived({from: params.from, to: params.to, ...commodityQuery(params.commodities.is), ...reportFilter.param});
    // The gate (a configured server, the P&L tab, and at least one panel
    // expanded) lives in `loadFlowsWhenWatched`. It reads the open flags and
    // the reconnect nonce itself, so expanding a panel after both were shut
    // fetches immediately and a reconnect retries.
    loadFlowsWhenWatched(() => ({tab: params.tab, query: flowsQuery}));
    const flowsPanel = $derived.by((): FlowsPanel | null => {
        if (params.tab !== "is") return null;
        const held = flows.query;
        const matches = held !== null && sameFlowsQuery(held, flowsQuery);
        return {
            view: dataView(flows.status, flows.value !== null, matches),
            report: flows.value,
            error: flows.error,
            retry: () => void flows.load(settings.serverUrl ?? "", flowsQuery),
        };
    });

    // Discriminate the report shape by its decoder-applied `kind` tag:
    // "balanceSheet" → BalanceSheetView, "incomeStatement" →
    // IncomeStatementView, untagged (cf/nw) → ReportTable. The tag exists
    // because THREE report types carry a `sections` array (SectionedReport,
    // BalanceSheetReport, IncomeStatementReport), so shape alone cannot tell
    // them apart — the FE-1 mistake, two shapes further on.

    /**
     * The report the export button may act on: the one being shown AND answering
     * exactly the query the controls currently describe. `exportInfo` builds the
     * filename and the title from `params`, so anything less lets the user
     * download `income-statement-….xlsx`, titled "Income Statement", holding
     * balance-sheet figures.
     */
    const exportable = $derived.by(() => {
        const held = reports.query;
        return shown !== null && held !== null && sameReportQuery(held, reportQuery) ? shown : null;
    });

    /**
     * Commodities the valuation had to skip — surfaced as a warning banner.
     *
     * `meta` is carried by every report that HAS a valuation step: net worth,
     * the balance sheet and now the income statement. This used to be gated on
     * "is a PeriodReport", so a balance sheet holding an unpriced GLD position
     * said nothing at all, which is the one thing a valued report must never do
     * about a commodity it silently left out of the total.
     *
     * `"meta" in shown` rather than a per-kind branch, deliberately: it is the
     * property that MAKES the claim, so a fourth valued report gets the banner by
     * existing rather than by someone remembering to add a case here.
     */
    const unpriced = $derived.by(() => (shown !== null && "meta" in shown ? (shown.meta?.unpriced ?? []) : []));
    /** Net worth leaves out what it cannot value, where the other reports keep it as itself, so its banner says so. */
    const unpricedLabel = $derived(
        params.tab === "nw" ? "Left out of net worth — no price or cost for:" : "Some holdings are not valued — no market price for:"
    );
    /** Whether the Cash flow choice leaves commodities out, which can keep its statement from reconciling. */
    const cfFiltered = $derived.by(() => {
        const choice = params.commodities.cf;
        if (choice === null) return false;
        return "only" in choice ? choice.only.length > 0 : choice.except.length > 0;
    });

    /**
     * Commodities valued from a purchase price, for want of a market one —
     * said beside the unpriced banner, since such a figure is an estimate the
     * reader should know about.
     */
    const fromCosts = $derived.by(() => (shown !== null && "meta" in shown ? (shown.meta?.fromCosts ?? []) : []));

    const exportInfo = $derived.by(() => {
        const span = `last ${params.count} ${params.interval} periods ending ${params.end}`;
        // The ranged reports name their range AND their grain, in the title and
        // the filename alike, so two exports of one range at different
        // intervals cannot overwrite each other or be mistaken for each other.
        const grain = INTERVAL_LABELS[params.interval].toLowerCase();
        switch (params.tab) {
            case "insights":
            case "subs":
            case "custom":
                // Self-hosted: Insights' startup export builds its own names
                // (`runSaasExport`), Custom's come from the engine, and
                // Subscriptions has none.
                return {title: TAB_LABELS[params.tab], params: "", filename: "report.xlsx"};
            case "bs":
                // No depth: the tab has no such control and asks the engine for
                // an unclamped report, so stamping one on the workbook would
                // advertise a setting the reader cannot see or reproduce.
                // Multi-period names its range and grain, as the P&L does, so two
                // exports to one date at different grains cannot collide.
                return bsMultiPeriod(params)
                    ? {
                          title: "Balance Sheet",
                          params: `${params.bsFrom} to ${params.asOf}, ${grain}${commodityNote()}`,
                          filename: `balance-sheet-${params.bsFrom}-to-${params.asOf}-${params.interval}.xlsx`,
                      }
                    : {title: "Balance Sheet", params: `as of ${params.asOf}${commodityNote()}`, filename: `balance-sheet-${params.asOf}.xlsx`};
            case "is":
                // The depth only when one is set: the workbook
                // follows the screen, and unlimited is the P&L's plain reading.
                return {
                    title: "Income Statement",
                    params: `${params.from} to ${params.to}, ${grain}${params.isDepth === null ? "" : `, depth ${params.isDepth}`}${params.isBudget ? ", with budget" : ""}${commodityNote()}`,
                    filename: `income-statement-${params.from}-to-${params.to}-${params.interval}.xlsx`,
                };
            case "cf":
                return {
                    title: "Statement of Cash Flows",
                    params: `${params.cfFrom} to ${params.cfTo}, ${grain}, depth ${params.depth}${commodityNote()}`,
                    filename: `cash-flow-${params.cfFrom}-to-${params.cfTo}-${params.interval}.xlsx`,
                };
            case "nw":
                return {title: "Net Worth", params: `${span}, depth ${params.depth}${commodityNote()}`, filename: `net-worth-${params.end}.xlsx`};
            case "accounts":
                return {
                    title: "Accounts",
                    params: `${params.cfFrom} to ${params.cfTo}, ${grain}, depth ${params.depth}${params.empty ? ", empty accounts shown" : ""}${accountFilter.size > 0 ? `, only ${[...accountFilter].sort().join(", ")}` : ""}${commodityNote()}`,
                    filename: `accounts-${params.cfFrom}-to-${params.cfTo}-${params.interval}.xlsx`,
                };
        }
    });

    /**
     * Insights exports only its startup metrics, and only when the
     * journal has recurring revenue. The export refetches the span on screen
     * with the per-customer matrix, which the dashboard never asks for.
     */
    const saasExportable = $derived(
        params.tab === "insights" && exportsStartup(saas.view, saas.query, saas.value, {start: params.insStart, end: params.insEnd, ...reportFilter.param})
    );

    async function runSaasExport(): Promise<void> {
        // The same asOf the dashboard's report was built with, so the workbook
        // and the screen agree on which months are complete.
        const filter = reportFilter.param;
        const report = await fetchSaasDetail(settings.serverUrl ?? "", {
            start: params.insStart,
            end: params.insEnd,
            asOf: saas.query?.asOf ?? today(),
            ...filter,
        });
        const {start, end} = report.period;
        const names = filteredNames({title: "Startup metrics", params: `${start} to ${end}`, filename: `startup-metrics-${start}-to-${end}.xlsx`}, filter.q);
        await exportSaasXlsx(report, names, names.filename);
    }

    /** Custom exports the table of the block on screen, when it was drawn. */
    const customExport = $derived.by(() => {
        const block = params.tab === "custom" && customReport.view === "data" ? (customReport.value?.shown ?? null) : null;
        return block === null || block.problem !== null || block.block?.hasTable !== true ? null : block;
    });

    /** Export the current report — the tagged shapes own their builders; nw uses exportXlsx. */
    function runExport(current: Filtered<AnyReport>): Promise<void> {
        const {filename, ...meta} = filteredNames(exportInfo, current.filter?.query);
        if (!("kind" in current)) return exportXlsx(current, meta, filename);
        switch (current.kind) {
            case "balanceSheet":
            case "balanceSheetColumns":
                return exportBalanceSheetXlsx(current, meta, filename);
            case "incomeStatement":
                return exportIncomeStatementXlsx(current, meta, filename);
            case "cashFlow":
                return exportCashFlowXlsx(current, meta, filename, current.base ?? journal.dominantCommodity);
            case "accounts":
                return exportAccountReportXlsx(accountsShown(current), meta, filename);
        }
    }
</script>

<svelte:head><title>Ledgeline — Reports</title></svelte:head>

<div class="flex flex-col gap-3">
    <div class="flex flex-wrap items-center justify-between gap-2">
        <ReportTabs bind:tab={params.tab} />
        {#if exportable !== null && !selfHosted}
            {@const current = exportable}
            <ExportButton run={() => runExport(current)} />
        {:else if saasExportable}
            <ExportButton run={runSaasExport} label="Export startup metrics as xlsx" />
        {:else if customExport !== null && settings.serverUrl !== null}
            <CustomExport serverUrl={settings.serverUrl} shown={customExport} />
        {/if}
    </div>

    {#if !selfHosted}
        <ReportControls
            bind:params
            {maxDepth}
            commodities={commodityOffer.offer}
            commoditiesRefusal={commodityOffer.refusal}
            {mainMoney}
            onCommodities={chooseCommodities}
            onDepth={chooseDepth}
        />
    {/if}
    <ChoiceNotKept />

    {#if unpriced.length > 0}
        <div class="alert rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="unpriced-warning">
            <span>{unpricedLabel} {unpriced.map(commodityName).join(", ")}</span>
        </div>
    {/if}
    {#if fromCosts.length > 0}
        <div class="alert rounded-box px-3 py-2 text-sm alert-info" role="status" data-testid="from-costs-notice">
            <span>
                Some holdings are valued from a purchase price — no market price for:
                {fromCosts.map((entry) => `${commodityName(entry.commodity)} in ${commodityName(entry.target)}, paid ${entry.date}`).join("; ")}
            </span>
        </div>
    {/if}

    <!-- The self-hosted tabs render their own <AsyncSection>; everything else
         shares this one, which puts the error branch BEFORE the data branches
         and asks only about `status`. Tested after them, and additionally gated
         on `report === null`, it could never fire once any report had loaded —
         so a failed refetch just kept serving the previous answer under the new
         controls' label (FE-5). -->
    {#if params.tab === "insights"}
        <InsightsDashboard bind:params serverUrl={settings.serverUrl} {styles} onCommodities={(choice) => chooseInPanel("insights", choice)} />
    {:else if params.tab === "subs"}
        <SubscriptionsPanel
            serverUrl={settings.serverUrl}
            {styles}
            choice={params.commodities.subs}
            onCommodities={(choice) => chooseInPanel("subs", choice)}
        />
    {:else if params.tab === "custom"}
        <CustomReportPanel serverUrl={settings.serverUrl} />
    {:else}
        <Refreshing busy={view === "data" && reports.refreshing} class="flex flex-col gap-3">
            <AsyncSection
                {view}
                value={shown}
                error={reports.error}
                testid="reports-error"
                label="the report"
                loadingLabel="Loading reports"
                onRetry={() => void reports.load(settings.serverUrl ?? "", reportQuery)}
            >
                {#snippet children(current)}
                    <FilterNotes filter={current.filter} />
                    {#if "kind" in current}
                        {#if current.kind === "balanceSheet" || current.kind === "balanceSheetColumns"}
                            <BalanceSheetView report={current} {styles} depthSpec={conf?.effectiveDepth.balancesheet ?? null} />
                        {:else if current.kind === "accounts"}
                            {@const narrowed = accountsShown(current)}
                            <div class="mb-2">
                                <AccountReportControls report={current} bind:selected={accountFilter} bind:empty={params.empty} />
                            </div>
                            <!-- The chart sits above the table it draws. -->
                            <AccountMetricsChart
                                report={narrowed}
                                commodity={chartCommodity(narrowed, accountsShownIn)}
                                interval={params.interval}
                                {styles}
                                collapsed={accountsCollapsed}
                            />
                            <AccountReportView report={narrowed} {styles} bind:collapsed={accountsCollapsed} filtered={accountFilter.size > 0} />
                        {:else if current.kind === "incomeStatement"}
                            <IncomeStatementView report={current} {styles} flows={flowsPanel} depthSpec={conf?.effectiveDepth.incomestatement ?? null} />
                        {:else}
                            <!-- The chart sits above the statement it draws. -->
                            <CashFlowChart report={current} {styles} />
                            <CashFlowStatementView report={current} {styles} base={current.base ?? journal.dominantCommodity} filtered={cfFiltered} />
                        {/if}
                    {:else}
                        <!-- The charts sit ABOVE the table they draw; the table is their
                         accessible twin. -->
                        <!-- `"buckets" in current` narrows the untagged union to the
                         PeriodReport both tabs hold (a SectionedReport has none). -->
                        {#if params.tab === "nw" && "buckets" in current}
                            <NetWorthChart report={current} {styles} />
                        {/if}
                        <ReportTable report={current} {styles} />
                    {/if}
                {/snippet}
            </AsyncSection>
        </Refreshing>
    {/if}
</div>

<ErrorToast message={journal.status === "error" ? journal.error : null} onRetry={() => void journal.refresh({force: true})} />
