<!-- Chart widget: LayerChart pie/line for the filtered period.
     - mode toggle (pie | line), interval select (line only), commodity select when >1 in use
     - one commodity at a time; never sums across commodities
     - colors: the theme's categorical chart tokens (`chartColors`) + muted gray for
       "(other)". That module documents the validator run and the slot order.
       Secondary encoding, required by the skill at this CVD separation, is the
       always-on legend, pad-angle gaps between pie slices, and full tooltips.
     - one shared magnitude ranking (the engine's, crates/ledgeline-core/src/view/
       series.rs) drives the colours AND whichever dataset is on screen, so an
       account keeps its hue across modes and only the active mode is computed;
       capped at 6 groups incl. "(other)".
     - the commodities it does not draw, among those with activity in the
       category on screen, are named under it: never dropped silently.
     - `conversion` is Home's Commodities choice (null as recorded), read the
       same way as the summary the selectors come from. -->
<script lang="ts">
    import {LineChart, PieChart, Tooltip} from "layerchart";
    import {decodeChart} from "#lib/api/journalViewDecode.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import type {CommodityQuery} from "#lib/components/commodityChoice.js";
    import ChartLegend from "#ui/components/ChartLegend.svelte";
    import {axisTickLabelProps, fittedTicks, labelFormatter, remPadding} from "#lib/components/periodAxis.js";
    import {rootPx} from "#ui/theme/scale.js";
    import type {RootCategory} from "#lib/domain/accounts.js";
    import {commodityName, DEFAULT_AMOUNT_STYLE} from "#lib/format/amounts.js";
    import {chartColors} from "#lib/format/chartColors.svelte.js";
    import type {ChartData, JournalSummary, PieDatum} from "#lib/journalView/types.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {commodityApiParams} from "#lib/stores/reports.svelte.js";
    import {formatChartValue, formatCompactChartValue, leadOf, OTHER, type Interval} from "./series";

    let {
        summary,
        depth,
        conversion = null,
        drawHint = false,
    }: {
        summary: JournalSummary | null;
        depth: number;
        /** Home's Commodities choice, or null as recorded. */
        conversion?: CommodityQuery | null;
        /** Whether Show in can draw everything in one commodity, so the not-drawn line says how. */
        drawHint?: boolean;
    } = $props();

    const MAX_GROUPS = 6;

    // Human labels for the category scope selector (root account groups).
    const GROUP_LABELS: Record<RootCategory, string> = {
        expense: "Expenses",
        revenue: "Income",
        asset: "Assets",
        liability: "Liabilities",
        equity: "Equity",
        other: "Other",
    };

    let mode = $state<"pie" | "line">("pie");
    let interval = $state<Interval>("monthly");
    let chosenCommodity = $state<string | null>(null);
    // Category scope: null = follow the default, which prefers "expenses" (the
    // most useful journal view) when present. "all" shows every category.
    let chosenGroup = $state<RootCategory | "all" | null>(null);

    const commodities = $derived(summary?.commodities ?? []);
    const commodity = $derived(
        chosenCommodity !== null && commodities.includes(chosenCommodity) ? chosenCommodity : (leadOf(summary)?.commodity ?? journal.dominantCommodity)
    );
    const entry = $derived(summary?.perCommodity.find((candidate) => candidate.commodity === commodity) ?? null);
    const style = $derived(entry?.style ?? DEFAULT_AMOUNT_STYLE);

    const groups = $derived(entry?.categories ?? []);
    // Resolve the active scope: honor an explicit pick that's still available,
    // otherwise default to expenses when present (else all categories).
    const group = $derived.by<RootCategory | "all">(() => {
        if (chosenGroup !== null && (chosenGroup === "all" || groups.includes(chosenGroup))) return chosenGroup;
        return groups.includes("expense") ? "expense" : "all";
    });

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
    let chart = $state.raw<ChartData | null>(null);
    let chartError = $state<string | null>(null);
    let chartToken = 0;
    $effect(() => {
        const target = journalView.query;
        const request = {
            mode,
            commodity,
            depth,
            category: group === "all" ? undefined : group,
            interval: mode === "line" ? interval : undefined,
            max: MAX_GROUPS,
        };
        const choice = conversion === null ? {} : commodityApiParams(conversion);
        const token = ++chartToken;
        if (target === null || summary === null || commodities.length === 0) {
            chart = null;
            return;
        }
        new LedgelineApi(target.serverUrl)
            .journalChart(target.filter, request, choice)
            .then(decodeChart)
            .then((next) => {
                if (token !== chartToken) return;
                chart = next;
                chartError = null;
            })
            .catch((error: unknown) => {
                if (token === chartToken) chartError = error instanceof Error ? error.message : String(error);
            });
    });
    const loading = $derived(summary === null || (commodities.length > 0 && chart === null && chartError === null));
    const pie = $derived(mode === "pie" ? (chart?.pie ?? []) : []);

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
    /** In rem (8/8/56/56px at 100 %); the bottom holds the axis and the legend. */
    const padding = $derived(remPadding({top: 0.5, right: 0.5, bottom: 3.5, left: 3.5}, root));
    const bucketLabel = $derived(labelFormatter(bucketLabels));
</script>

<div class="w-full">
    <div class="mb-2 flex flex-wrap items-center gap-2">
        <div class="join" role="group" aria-label="Chart mode">
            <button
                type="button"
                class="btn join-item btn-xs {mode === 'pie' ? 'btn-active' : ''}"
                aria-pressed={mode === "pie"}
                onclick={() => (mode = "pie")}
            >
                Pie
            </button>
            <button
                type="button"
                class="btn join-item btn-xs {mode === 'line' ? 'btn-active' : ''}"
                aria-pressed={mode === "line"}
                onclick={() => (mode = "line")}
            >
                Line
            </button>
        </div>
        {#if mode === "line"}
            <select class="select w-28 select-xs" bind:value={interval} aria-label="Interval">
                <option value="daily">Daily</option>
                <option value="weekly">Weekly</option>
                <option value="monthly">Monthly</option>
            </select>
        {/if}
        {#if commodities.length > 1}
            <select class="select w-24 select-xs" value={commodity} onchange={(e) => (chosenCommodity = e.currentTarget.value)} aria-label="Commodity">
                {#each commodities as c (c)}
                    <option value={c}>{c}</option>
                {/each}
            </select>
        {/if}
        {#if groups.length > 1}
            <select
                class="select w-32 select-xs"
                value={group}
                onchange={(e) => (chosenGroup = e.currentTarget.value as RootCategory | "all")}
                aria-label="Category"
            >
                <option value="all">All categories</option>
                {#each groups as g (g)}
                    <option value={g}>{GROUP_LABELS[g]}</option>
                {/each}
            </select>
        {/if}
    </div>

    {#if loading}
        <div class="flex justify-center py-10" aria-label="Loading chart"><span class="loading loading-spinner"></span></div>
    {:else if chartError !== null}
        <p class="py-10 text-center text-sm text-error-text">Couldn't draw the chart: {chartError}</p>
    {:else if mode === "pie"}
        {#if pieSlices.length === 0}
            <p class="py-10 text-center text-sm text-muted">
                {#if pieCredits.length === 0}
                    No {commodity} activity in the filtered period.
                {:else}
                    Every {commodity} category nets to a credit in this period, so there is nothing for a pie to divide.
                {/if}
            </p>
        {:else}
            <div class="h-64 w-full sm:h-72" data-testid="insights-pie">
                <PieChart
                    data={pieSlices}
                    key="account"
                    label="account"
                    value={(d) => d.value}
                    cRange={pieSlices.map((d) => colorOf[d.account] ?? chartColors.other)}
                    padAngle={0.02}
                    legend={{placement: "right", orientation: "vertical", classes: {root: "hidden sm:block"}}}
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
            <!-- legend fallback for narrow screens (identity is never color-alone) -->
            <ChartLegend
                entries={pieSlices.map((d) => ({key: d.account, label: d.account, color: colorOf[d.account] ?? chartColors.other}))}
                class="mt-1 sm:hidden"
            />
        {/if}
        <!-- Categories that net to a credit have no area in a pie; name them instead of drawing them positive. -->
        {#if pieCredits.length > 0}
            <p class="mt-1 px-1 text-xs text-muted" data-testid="insights-pie-credits">
                Not shown (net credit in this period): {pieCredits.map((d) => `${d.account} ${d.formatted}`).join(", ")}.
            </p>
        {/if}
    {:else if rows.length === 0}
        <p class="py-10 text-center text-sm text-muted">No {commodity} activity in the filtered period.</p>
    {:else}
        <div class="h-64 w-full sm:h-72" data-testid="insights-line">
            <LineChart
                data={rows}
                x={(d) => d.i}
                series={lineSeries}
                legend
                brush={false}
                points={rows.length <= 31}
                {padding}
                props={{
                    xAxis: {format: bucketLabel, ticks: xTicks, tickLabelProps},
                    yAxis: {format: (v: number) => formatCompactChartValue(v, commodity, style), tickLabelProps},
                    spline: {class: "stroke-2"},
                    tooltip: {
                        header: {format: bucketLabel},
                        item: {format: (v: number) => formatChartValue(v, commodity, style)},
                    },
                }}
            />
        </div>
    {/if}
    {#if !loading && chartError === null && notDrawn.length > 0}
        <p class="mt-1 px-1 text-xs text-muted" data-testid="insights-not-drawn">
            Drawn in {commodityName(commodity)}. Not drawn: {notDrawn.join(", ")}.
            {#if drawHint}
                To draw everything, pick a commodity under <strong>Show in</strong> on the Commodities button (<kbd class="kbd kbd-xs">C</kbd>).
            {/if}
        </p>
    {/if}
</div>
