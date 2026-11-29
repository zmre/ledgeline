<!-- A dataset as a chart (plan 49 §6.2): bar, stacked bar, line, area, pie or
     waterfall, all LayerChart with the app's chart styling.

     The model picked the kind and the columns; every number is the engine's
     exact quantity (`data.ts chartData`) and every colour is the theme's
     palette (`chartColors`): categorical slots in fixed order, folding to the
     muted "other" past the last, never generated. A waterfall is a sign
     encoding, so its steps take the flow pair (in above, out below) and its
     total the first slot. Identity is never colour alone: two or more series
     get the always-visible legend, a pie always does, and every mark has a
     tooltip. One series needs no legend: the tab's title names it.

     What can't be drawn honestly (several commodities in a cell, a pie with
     more than eight slices) is a sentence instead of a chart. -->
<script lang="ts">
    import {AreaChart, BarChart, LineChart, PieChart, Tooltip} from "layerchart";
    import ChartLegend from "#ui/components/ChartLegend.svelte";
    import {rootPx} from "#ui/theme/scale.js";
    import {axisTickLabelProps, fittedTicks, labelFormatter, remPadding} from "#lib/components/periodAxis.js";
    import type {CommodityStyles} from "#lib/api/normalize.js";
    import {styleOf} from "#lib/format/amounts.js";
    import {chartColors} from "#lib/format/chartColors.svelte.js";
    import {formatChartValue, formatCompactChartValue} from "#lib/insights/series.js";
    import type {ChartKind} from "../types";
    import {waterfall, type ChartRow, type ChartSeries, type WaterfallBar} from "./data";

    let {
        kind,
        rows,
        series,
        styles = new Map(),
        container = $bindable(null),
    }: {
        kind: ChartKind;
        rows: readonly ChartRow[];
        series: readonly ChartSeries[];
        /** The journal's display styles, for axis and tooltip figures. */
        styles?: CommodityStyles;
        /** The element holding the chart, for the SVG/PNG downloads. */
        container?: HTMLElement | null;
    } = $props();

    // One commodity on the value axis: the first series' (`chartData` refuses mixed columns).
    const commodity = $derived(series.find((s) => s.commodity !== null)?.commodity ?? "");
    const style = $derived(styleOf(styles, commodity));
    const full = (v: number): string => (commodity === "" ? v.toLocaleString() : formatChartValue(v, commodity, style));
    const compact = (v: number): string => formatCompactChartValue(v, commodity, style);

    interface Point {
        i: number;
        x: string;
        values: Record<string, number>;
    }
    const points = $derived<Point[]>(rows.map((row, i) => ({i, x: row.x, values: row.values})));
    const labels = $derived(rows.map((row) => row.x));

    const colored = $derived(series.map((s, i) => ({...s, color: chartColors.colorAt(i)})));
    const chartSeries = $derived(colored.map((s) => ({key: s.key, label: s.key, color: s.color, value: (d: Point) => d.values[s.key] ?? 0})));
    const legend = $derived(
        colored.length >= 2
            ? colored.map((s) => ({key: s.key, label: s.key, color: s.color, swatch: kind === "line" ? ("line" as const) : ("square" as const)}))
            : []
    );

    const root = $derived(rootPx());
    const tickLabelProps = $derived(axisTickLabelProps(root));
    const padding = $derived(remPadding({top: 0.5, right: 0.5, bottom: 2.5, left: 3.5}, root));
    const xTicks = $derived(fittedTicks(labels, root));
    const xLabel = $derived(labelFormatter(labels));
    const axisProps = $derived({
        xAxis: {format: xLabel, ticks: xTicks, tickLabelProps},
        yAxis: {format: compact, tickLabelProps},
        tooltip: {header: {format: xLabel}, item: {format: full}},
    });

    // Waterfall: each step from the running total before it to the one after, then the total from zero.
    const bars = $derived<(WaterfallBar & {i: number})[]>(
        kind === "waterfall" && series.length > 0 ? waterfall(rows, series[0].key).map((bar, i) => ({...bar, i})) : []
    );
    const barLabels = $derived(bars.map((bar) => bar.x));
    const STEP_LABELS = {up: "Increase", down: "Decrease", total: "Total"} as const;
    const stepColor = $derived({up: chartColors.flowIn, down: chartColors.flowOut, total: chartColors.colorAt(0)});
    const waterfallSeries = $derived(
        (["up", "down", "total"] as const)
            .map((step) => ({
                key: step,
                label: STEP_LABELS[step],
                color: stepColor[step],
                data: bars.filter((bar) => bar.step === step),
                value: (d: WaterfallBar) => [d.start, d.end],
            }))
            .filter((s) => s.data.length > 0)
    );

    // Pie: one slice per row, coloured by slot in row order; past the last slot, the muted fold colour.
    const slices = $derived(
        kind === "pie" && series.length > 0
            ? rows.map((row, i) => ({key: `${i}`, label: row.x, value: row.values[series[0].key] ?? 0, color: chartColors.colorAt(i)}))
            : []
    );
    const pieTotal = $derived(slices.reduce((sum, slice) => sum + slice.value, 0));
</script>

<div class="flex flex-col gap-1" data-testid="dataset-chart" data-kind={kind}>
    <div class="h-72 w-full sm:h-80" bind:this={container}>
        {#if kind === "line"}
            <LineChart
                data={points}
                x={(d) => d.i}
                series={chartSeries}
                brush={false}
                points={points.length <= 31}
                {padding}
                props={{...axisProps, spline: {class: "stroke-2"}}}
            />
        {:else if kind === "area"}
            <AreaChart
                data={points}
                x={(d) => d.i}
                series={chartSeries}
                seriesLayout={chartSeries.length > 1 ? "stack" : "overlap"}
                brush={false}
                {padding}
                props={axisProps}
            />
        {:else if kind === "bar" || kind === "stacked_bar"}
            <BarChart
                data={points}
                x={(d) => d.i}
                series={chartSeries}
                seriesLayout={kind === "stacked_bar" ? "stack" : chartSeries.length > 1 ? "group" : "overlap"}
                bandPadding={0.3}
                {padding}
                props={axisProps}
            />
        {:else if kind === "waterfall"}
            <BarChart
                data={bars}
                x={(d) => d.i}
                series={waterfallSeries}
                seriesLayout="overlap"
                bandPadding={0.3}
                {padding}
                props={{
                    xAxis: {format: labelFormatter(barLabels), ticks: fittedTicks(barLabels, root), tickLabelProps},
                    yAxis: {format: compact, tickLabelProps},
                    tooltip: {
                        header: {format: labelFormatter(barLabels)},
                        item: {format: (v: number | number[]) => (Array.isArray(v) ? full((v[1] ?? 0) - (v[0] ?? 0)) : full(v))},
                    },
                }}
            />
        {:else if kind === "pie"}
            <PieChart data={slices} key="key" label="label" value={(d) => d.value} cRange={slices.map((s) => s.color)} padAngle={0.02}>
                {#snippet tooltip()}
                    <Tooltip.Root>
                        {#snippet children({data})}
                            {@const d = data as (typeof slices)[number]}
                            <div class="flex items-center gap-2 text-xs">
                                <span class="inline-block h-2 w-2 rounded-full" style="background:{d.color}"></span>
                                <span class="text-muted">{d.label}</span>
                                <span class="font-semibold">{full(d.value)}</span>
                            </div>
                        {/snippet}
                    </Tooltip.Root>
                {/snippet}
            </PieChart>
        {/if}
    </div>
    {#if kind === "pie"}
        <ChartLegend
            entries={slices.map((s) => ({
                key: s.key,
                label: s.label,
                color: s.color,
                extra: pieTotal > 0 ? `${((s.value / pieTotal) * 100).toFixed(1)}%` : undefined,
            }))}
            testid="dataset-chart-legend"
        />
    {:else if kind === "waterfall"}
        <ChartLegend
            entries={waterfallSeries.map((s) => ({key: s.key, label: s.label, color: s.color, swatch: "square" as const}))}
            testid="dataset-chart-legend"
        />
    {:else if legend.length > 0}
        <ChartLegend entries={legend} testid="dataset-chart-legend" />
    {/if}
</div>
