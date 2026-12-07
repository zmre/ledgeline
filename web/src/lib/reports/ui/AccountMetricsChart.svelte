<!-- The Accounts report's chart (2026-12-06): shown above the table once ONE
     commodity is chosen and there is more than one period. One line per
     displayed account with nothing displayed beneath it, each point the
     table's own cell (`accountCharts`), one chart per reading the table holds,
     since a closing balance and a period's change never share an axis.

     The table below is the chart's accessible twin. -->
<script lang="ts">
    import PeriodLineChart from "#lib/components/PeriodLineChart.svelte";
    import type {AmountStyle} from "#lib/domain/types.js";
    import {commodityName, styleOf} from "#lib/format/amounts.js";
    import {formatChartValue, formatCompactChartValue} from "#lib/insights/series.js";
    import type {AccountReport} from "#lib/reports/types.js";
    import {accountCharts, axisUnit, chartNote, chartReading, chartShown, cumulativeChart} from "./accountMetrics";
    import type {ReportInterval} from "./params";

    let {
        report,
        commodity,
        interval,
        styles,
        collapsed,
    }: {
        /** The report as the table shows it: narrowed to `commodity` and the chosen accounts. */
        report: AccountReport;
        commodity: string | null;
        interval: ReportInterval;
        styles: ReadonlyMap<string, AmountStyle>;
        /** The table's closed rows: a collapsed parent is one line. */
        collapsed: ReadonlySet<string>;
    } = $props();

    const charts = $derived(commodity !== null && chartShown(commodity, report) ? accountCharts(report, commodity, collapsed) : []);
    const unit = $derived(commodity ?? "");
    const style = $derived(styleOf(styles, unit));
    const format = $derived((n: number) => formatChartValue(n, unit, style));
    const formatAxis = $derived((n: number) => formatCompactChartValue(n, axisUnit(unit), style));
    /** Change charts read as running totals from the window's start (memory-only). */
    let running = $state(false);
    const labels = $derived(report.periods.map((period) => period.label));
</script>

{#if charts.length > 0}
    <section class="flex flex-col gap-4 rounded-box bg-base-200 p-3" data-testid="account-metrics-chart">
        {#each charts as raw (raw.reading)}
            {@const chart = running ? cumulativeChart(raw) : raw}
            <div data-reading={chart.reading}>
                <PeriodLineChart
                    heading="{commodityName(unit)}: {chartReading(chart.reading, interval, running)}"
                    note={chartNote(chart)}
                    {labels}
                    series={chart.series}
                    formatValue={format}
                    {formatAxis}
                    includeZero
                    testid="account-metrics-chart-{chart.reading}"
                >
                    {#snippet actions()}
                        {#if chart.reading === "change"}
                            <label class="label cursor-pointer gap-2 text-sm">
                                <input type="checkbox" class="checkbox checkbox-sm" bind:checked={running} data-testid="account-metrics-running" />
                                Running total
                            </label>
                        {/if}
                    {/snippet}
                </PeriodLineChart>
            </div>
        {/each}
    </section>
{/if}
