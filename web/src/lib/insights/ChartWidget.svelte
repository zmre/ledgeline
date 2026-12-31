<!-- Chart widget: LayerChart pie/line for the filtered period.
     - what it shows (mode, interval, commodity, category, grouping) is `scope`; the controls are ChartControls
     - by payee or by tag it is ChartBars, and a click on a bar adds it to the journal's search
     - one commodity at a time; never sums across commodities
     - colors: the theme's categorical chart tokens (`chartColors`) + muted gray for
       "(other)". That module documents the validator run and the slot order.
       Secondary encoding, required by the skill at this CVD separation, is the
       always-on legend (SelectableLegend, in a box of its own beside or under
       the plot, so it never covers it), pad-angle gaps between pie slices, and full tooltips.
     - one shared magnitude ranking (the engine's, crates/ledgeline-core/src/view/
       series.rs) drives the colours AND whichever dataset is on screen, so an
       account keeps its hue across modes and only the active mode is computed;
       capped at 6 groups incl. "(other)".
     - the commodities it does not draw, among those with activity in the
       category on screen, are named under it: never dropped silently.
     - `conversion` is Home's Commodities choice (null as recorded), read the
       same way as the summary the selectors come from.
     - from `md` the plot is `--ll-insights-body` tall (InsightsPanel), which
       follows the window's height. -->
<script lang="ts">
    import {LineChart, PieChart, Tooltip, type ChartState} from "layerchart";
    import {decodeNarrowed} from "#lib/api/filterDecode.js";
    import {decodeChart} from "#lib/api/journalViewDecode.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import type {CommodityQuery} from "#lib/components/commodityChoice.js";
    import {axisTickLabelProps, fittedTicks, labelFormatter, remPadding} from "#lib/components/periodAxis.js";
    import {rootPx} from "#ui/theme/scale.js";
    import {commodityName, DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
    import {chartColors} from "#lib/format/chartColors.svelte.js";
    import type {ChartBar, JournalSummary, PieDatum} from "#lib/journalView/types.js";
    import {filters} from "#lib/stores/filters.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {commodityApiParams} from "#lib/stores/reports.svelte.js";
    import ChartBars from "./ChartBars.svelte";
    import type {ChartScope} from "./chartScope.svelte.js";
    import SelectableLegend from "./SelectableLegend.svelte";
    import {formatChartValue, formatCompactChartValue, OTHER} from "./series";

    let {
        summary,
        scope,
        depth,
        conversion = null,
        drawHint = false,
    }: {
        summary: JournalSummary | null;
        scope: ChartScope;
        depth: number;
        /** Home's Commodities choice, or null as recorded. */
        conversion?: CommodityQuery | null;
        /** Whether Show in can draw everything in one commodity, so the not-drawn line says how. */
        drawHint?: boolean;
    } = $props();

    const MAX_GROUPS = 6;

    const mode = $derived(scope.mode);
    const interval = $derived(scope.interval);
    const commodities = $derived(scope.commodities);
    const commodity = $derived(scope.commodity);
    const group = $derived(scope.group);
    /** What the engine is asked for `group` by: nothing for every account. */
    const category = $derived(group === "all" ? undefined : group);
    const style = $derived(scope.entry?.style ?? DEFAULT_AMOUNT_STYLE);

    // The other commodities with activity in the category on screen: what
    // this chart of one commodity leaves out, named under it.
    const notDrawn = $derived(
        (summary?.perCommodity ?? [])
            .filter((other) => other.commodity !== commodity && (group === "all" ? other.categories.length > 0 : other.categories.includes(group)))
            .map((other) => commodityName(other.commodity))
    );

    // The chart itself comes from the engine (`/api/journal/chart`): one
    // ranking pass plus ONLY the mode on screen, for the filtered view the
    // summary describes. Re-asked whenever any input moves; a response for
    // inputs that have since changed is dropped by the token.
    const chart = $derived(scope.drawn);
    let chartError = $state<string | null>(null);
    let chartToken = 0;
    $effect(() => {
        const target = journalView.query;
        const request = {
            mode,
            commodity,
            depth,
            category,
            interval: mode === "line" ? interval : undefined,
            max: MAX_GROUPS,
            group: scope.groupBy,
            similar: scope.similar ? ("1" as const) : undefined,
        };
        const choice = conversion === null ? {} : commodityApiParams(conversion);
        const token = ++chartToken;
        if (target === null || summary === null || commodities.length === 0) {
            scope.drawn = null;
            return;
        }
        new LedgelineApi(target.serverUrl)
            .journalChart(target.filter, request, choice)
            .then(decodeChart)
            .then((next) => {
                if (token !== chartToken) return;
                scope.drawn = next;
                chartError = null;
            })
            .catch((error: unknown) => {
                if (token === chartToken) chartError = error instanceof Error ? error.message : String(error);
            });
    });
    const loading = $derived(summary === null || (commodities.length > 0 && chart === null && chartError === null));
    const pie = $derived(mode === "pie" ? (chart?.pie ?? []) : []);
    const bars = $derived(chart?.bars ?? null);

    /** Narrow the search to a bar. The engine writes the query, and a search typed meanwhile wins. */
    let narrowError = $state<string | null>(null);
    async function narrowTo(bar: ChartBar): Promise<void> {
        const target = journalView.query;
        if (target === null || bars === null) return;
        const text = filters.value.query;
        try {
            const narrowed = decodeNarrowed(
                await new LedgelineApi(target.serverUrl).filterNarrow(text, {
                    by: bars.by,
                    name: bar.name,
                    similar: scope.byPayee && scope.similar,
                    category,
                })
            );
            narrowError = null;
            if (filters.value.query === text) filters.setQuery(narrowed);
        } catch (error) {
            narrowError = error instanceof Error ? error.message : String(error);
        }
    }

    // A pie encodes parts of a whole by AREA, and a negative part has none.
    // Drawing |value| (the old behaviour) turned a −$500 travel refund into a
    // positive wedge worth a fifth of a $2,000 rent pie, and inflated the whole
    // from the true $1,500 net to $2,500 — only the tooltip carried the sign.
    // Netting is not an option either: the engine already nets per account
    // group, so a negative datum IS that category's net credit for the period
    // and has nothing left to net into.
    //
    // So the pie draws the positive parts, whose areas do sum to the whole it
    // claims to partition, and the credits are named underneath with their
    // signed amounts rather than silently redrawn as spending.
    const pieSlices = $derived(pie.filter((d) => d.value > 0));
    const pieCredits = $derived(pie.filter((d) => d.value < 0));
    const line = $derived(mode === "line" ? (chart?.line ?? []) : []);

    // Color follows the account, not the mode, by construction: slots are
    // assigned from the engine's group ORDER — the shared magnitude ranking
    // folded to MAX_GROUPS, which is the order both datasets come back in — so
    // an account keeps its hue when you toggle pie/line even if one mode drops
    // it (a pie omits accounts that net to zero; a line omits accounts with no
    // buckets). `colorAt` folds past the last slot rather than wrapping.
    const colorOf: Record<string, string> = $derived.by(() => {
        const colors: Record<string, string> = {[OTHER]: chartColors.other};
        let slot = 0;
        for (const account of chart?.groups ?? []) {
            colors[account] ??= chartColors.colorAt(slot++);
        }
        return colors;
    });

    // Line chart rows: one row per bucket, x is the bucket index (string buckets,
    // even spacing); every series is zero-filled to the same bucket list.
    interface Row {
        i: number;
        bucket: string;
        values: Record<string, number>;
    }
    const rows: Row[] = $derived.by(() => {
        if (line.length === 0) return [];
        return line[0].points.map((p, i) => {
            const values: Record<string, number> = {};
            for (const s of line) values[s.account] = s.points[i]?.value ?? 0;
            return {i, bucket: p.bucket, values};
        });
    });
    const lineSeries = $derived(
        line.map((s) => ({
            key: s.account,
            label: s.account,
            color: colorOf[s.account] ?? chartColors.other,
            value: (d: Row) => d.values[s.account] ?? 0,
        }))
    );
    // Explicit integer ticks so index-based x labels never land between buckets
    // — `periodAxis` owns both that rule and the width-aware spacing, for every
    // period chart.
    const bucketLabels = $derived(rows.map((r) => r.bucket));
    /** px per rem, live: the axis labels and the padding that holds them follow the interface scale. */
    const root = $derived(rootPx());
    const xTicks = $derived(fittedTicks(bucketLabels, root));
    const tickLabelProps = $derived(axisTickLabelProps(root));
    /** In rem (8/28/28/56px at 100 %); the right is half an x label, which is centred on the last point. */
    const padding = $derived(remPadding({top: 0.5, right: 1.75, bottom: 1.75, left: 3.5}, root));
    /** Drops the x labels clear of the lowest y label, which the first one is centred under. */
    const X_TICK_REM = 0.5;
    const bucketLabel = $derived(labelFormatter(bucketLabels));

    // The chart on screen, for the legend to pick accounts out of.
    let pieContext = $state<ChartState<PieDatum>>();
    let lineContext = $state<ChartState<Row>>();
    const context = $derived(mode === "pie" ? pieContext : lineContext);
    const selected = $derived((context?.series.selectedKeys.current ?? []).map(String));
    function highlight(key: string | null): void {
        if (context !== undefined) context.series.highlightKey = key;
    }

    const legend = $derived(
        mode === "pie"
            ? pieSlices.map((d) => ({key: d.account, color: colorOf[d.account] ?? chartColors.other, amount: d.formatted}))
            : lineSeries.map((s) => ({key: s.key, color: s.color}))
    );

    /** A sentence where the plot would be. */
    const MESSAGE = "flex items-center justify-center py-10 text-center text-sm md:min-h-(--ll-insights-body) md:py-0";
</script>

<!-- Beside or under the plot: the legend, then what the plot leaves out. -->
{#snippet aside(width: string, column: string)}
    <div class={["flex w-full min-w-0 flex-col gap-1", width]}>
        <SelectableLegend
            entries={legend}
            {selected}
            {column}
            swatch={mode === "pie" ? "dot" : "line"}
            onToggle={(key) => context?.series.selectedKeys.toggle(key)}
            onHighlight={highlight}
        />
        <!-- Categories that net to a credit have no area in a pie; name them instead of drawing them positive. -->
        {#if pieCredits.length > 0}{@render credits()}{/if}
        {#if notDrawn.length > 0}{@render omitted()}{/if}
    </div>
{/snippet}

{#snippet credits()}
    <p class="px-1 text-xs text-muted" data-testid="insights-pie-credits">
        Not shown (net credit in this period): {pieCredits.map((d) => `${d.account} ${d.formatted}`).join(", ")}.
    </p>
{/snippet}

{#snippet omitted()}
    <p class="px-1 text-xs text-muted" data-testid="insights-not-drawn">
        Drawn in {commodityName(commodity)}. Not drawn: {notDrawn.join(", ")}.
        {#if drawHint}
            To draw everything, pick a commodity under <strong>Show in</strong> on the Commodities button
            <span class="whitespace-nowrap">(<kbd class="kbd kbd-xs">C</kbd>).</span>
        {/if}
    </p>
{/snippet}

<div class="w-full min-w-0">
    {#if loading}
        <div class={MESSAGE} aria-label="Loading chart"><span class="loading loading-spinner"></span></div>
    {:else if chartError !== null}
        <p class={[MESSAGE, "text-error-text"]}>Couldn't draw the chart: {chartError}</p>
    {:else if bars !== null && bars.rows.length > 0}
        <div class="flex w-full min-w-0 flex-col gap-1">
            <ChartBars {bars} onPick={(bar) => void narrowTo(bar)} />
            {#if narrowError !== null}<p class="px-1 text-xs text-error-text" role="alert">Couldn't add it to the search: {narrowError}</p>{/if}
            {#if notDrawn.length > 0}{@render omitted()}{/if}
        </div>
    {:else if mode === "pie" && pieSlices.length > 0}
        <div class="flex flex-col items-center gap-x-8 gap-y-2 sm:flex-row sm:justify-center">
            <div class="h-64 w-full shrink-0 sm:h-72 sm:w-72 md:h-(--ll-insights-body) md:w-(--ll-insights-body)" data-testid="insights-pie">
                <PieChart
                    bind:context={pieContext}
                    data={pieSlices}
                    key="account"
                    label="account"
                    value={(d) => d.value}
                    cRange={pieSlices.map((d) => colorOf[d.account] ?? chartColors.other)}
                    padAngle={0.02}
                >
                    {#snippet tooltip()}
                        <Tooltip.Root>
                            {#snippet children({data})}
                                {@const d = data as PieDatum}
                                <div class="flex items-center gap-2 text-xs">
                                    <span class="inline-block h-2 w-2 rounded-full" style="background:{colorOf[d.account] ?? chartColors.other}"></span>
                                    <span class="text-muted">{d.account}</span>
                                    <span class="font-semibold">{d.formatted}</span>
                                </div>
                            {/snippet}
                        </Tooltip.Root>
                    {/snippet}
                </PieChart>
            </div>
            {@render aside("sm:max-w-md sm:flex-1", "sm:grid-cols-1")}
        </div>
    {:else if mode === "line" && rows.length > 0}
        <!-- The legend goes beside it only from `lg`: a line needs the width more. -->
        <div class="flex flex-col gap-x-6 gap-y-2 lg:flex-row lg:items-center">
            <div class="h-64 w-full min-w-0 sm:h-72 md:h-(--ll-insights-body) lg:flex-1" data-testid="insights-line">
                <LineChart
                    bind:context={lineContext}
                    data={rows}
                    x={(d) => d.i}
                    series={lineSeries}
                    brush={false}
                    points={rows.length <= 31}
                    {padding}
                    props={{
                        xAxis: {format: bucketLabel, ticks: xTicks, tickLabelProps, tickLength: X_TICK_REM * root},
                        yAxis: {format: (v: number) => formatCompactChartValue(v, commodity, style), tickLabelProps},
                        spline: {class: "stroke-2"},
                        tooltip: {
                            header: {format: bucketLabel},
                            item: {format: (v: number) => formatChartValue(v, commodity, style)},
                        },
                    }}
                />
            </div>
            {@render aside("lg:w-64 lg:shrink-0", "lg:grid-cols-1")}
        </div>
    {:else}
        <p class={[MESSAGE, "text-muted"]}>
            {#if pieCredits.length > 0}
                Every {commodity} category nets to a credit in this period, so there is nothing for a pie to divide.
            {:else}
                No {commodity} activity in the filtered period.
            {/if}
        </p>
        {#if pieCredits.length > 0}{@render credits()}{/if}
        {#if notDrawn.length > 0}{@render omitted()}{/if}
    {/if}
</div>
