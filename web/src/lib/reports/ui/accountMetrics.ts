// The Accounts report read in one commodity (2026-12-06): the line chart
// above the table once the report is in a single commodity. For journals that
// count things other than money — commits, km, reps, stars — where a cell
// reading "110 commit / 258752 line / 22 pr" is hard to follow, and for money
// alike ($ only, EUR only).
//
// The engine narrows and converts the report (the Commodities control); the
// chart plots exactly the numbers the table shows.

import type {PeriodSeries} from "#lib/components/periodSeries.js";
import {rankCommodities, toNumber, type MixedAmount} from "#lib/domain/money.js";
import type {AccountReading, AccountReport} from "#lib/reports/types.js";
import {accountDisplaySections, visibleAccountRows} from "./accountReportRows";
import type {ReportInterval} from "./params";

/** The most lines one chart draws; the rest are named in a note. */
export const CHART_LINE_CAP = 10;

/**
 * Every commodity the report mentions, most-used first (ties alphabetical) —
 * `rankCommodities`, the tally every other commodity picker opens on.
 */
export function reportCommodities(report: AccountReport): string[] {
    function* amounts(): Generator<MixedAmount> {
        for (const section of report.sections) {
            yield section.summary;
            yield* section.totals;
            for (const row of section.rows) {
                yield row.summary;
                yield* row.values;
            }
        }
    }
    return rankCommodities(amounts());
}

/**
 * The one commodity the chart draws in: what the report was shown in, else
 * the report's only commodity (a choice of "AAPL only", or a journal that
 * counts one thing); null while it holds several.
 */
export function chartCommodity(report: AccountReport, showIn: string | null): string | null {
    if (showIn !== null) return showIn;
    const present = reportCommodities(report);
    return present.length === 1 ? present[0]! : null;
}

/** One chart: the lines of every section read one way. */
export interface AccountChart {
    reading: AccountReading;
    /** At most the cap, in table order. */
    series: PeriodSeries[];
    /** How many accounts had something to draw, before the cap. */
    available: number;
}

/**
 * Drop the leading account segments every name shares, so twenty lines under
 * `github:zmre:ledgeline:` are told apart by what differs. The last segment
 * always stays, and a lone line keeps its full name.
 */
export function shortAccountNames(accounts: readonly string[]): string[] {
    if (accounts.length < 2) return [...accounts];
    const split = accounts.map((account) => account.split(":"));
    const shortest = Math.min(...split.map((segments) => segments.length));
    let shared = 0;
    while (shared < shortest - 1 && split.every((segments) => segments[shared] === split[0]![shared])) shared += 1;
    return split.map((segments) => segments.slice(shared).join(":"));
}

/**
 * The charts for a report already narrowed to `commodity` (and to the chosen
 * accounts): one per reading the table holds, balances first where the table
 * has them first.
 *
 * A line is a DISPLAYED row with no displayed row beneath it — a leaf, or a
 * parent the user collapsed — so the chart follows the depth slider and the
 * disclosures, and never draws a parent beside the children it is the sum of
 * (the Net Worth chart's rule). Each point is the table's own cell: a balance
 * section's closing balance, a change section's movement in the period; the
 * two are never drawn on one axis. Rows with nothing to draw are left out,
 * and past `cap` only the largest stay, by the sum of their cells' sizes over
 * the window, kept in table order so the legend reads like the table.
 */
export function accountCharts(report: AccountReport, commodity: string, collapsed: ReadonlySet<string>, cap: number = CHART_LINE_CAP): AccountChart[] {
    const byReading = new Map<AccountReading, {account: string; values: number[]}[]>();
    for (const section of accountDisplaySections(report)) {
        const lines = byReading.get(section.reading) ?? [];
        for (const {display, parent, expanded} of visibleAccountRows(section.rows, collapsed)) {
            if (parent && expanded) continue;
            const values = display.row.values.map((value) => {
                const qty = value.get(commodity);
                return qty === undefined ? 0 : toNumber(qty);
            });
            if (values.some((n) => n !== 0)) lines.push({account: display.row.account, values});
        }
        byReading.set(section.reading, lines);
    }
    return [...byReading.entries()]
        .filter(([, lines]) => lines.length > 0)
        .map(([reading, lines]) => {
            const size = (values: readonly number[]): number => values.reduce((sum, n) => sum + Math.abs(n), 0);
            const kept = new Set(
                [...lines]
                    .sort((a, b) => size(b.values) - size(a.values))
                    .slice(0, cap)
                    .map((line) => line.account)
            );
            const shown = lines.filter((line) => kept.has(line.account));
            const names = shortAccountNames(shown.map((line) => line.account));
            return {reading, series: shown.map((line, i) => ({name: names[i]!, values: line.values})), available: lines.length};
        });
}

const INTERVAL_NOUNS: Partial<Record<ReportInterval, string>> = {daily: "day", weekly: "week", monthly: "month", quarterly: "quarter", yearly: "year"};

/**
 * Each value replaced by the sum of it and every value before it: a change
 * chart read as a running total from the window's first period. For counters
 * kept in untyped accounts (stars, lines of code), whose cells are each
 * period's change. A gap stays a gap. The total starts at zero at the window's start, not at
 * the journal's; an asset-typed account already reads as a true balance.
 */
export function runningTotals(values: readonly (number | null)[]): (number | null)[] {
    let sum = 0;
    return values.map((n) => (n === null ? null : (sum += n)));
}

/** A chart with every change line turned into its running total; a balance chart is unchanged. */
export function cumulativeChart(chart: AccountChart): AccountChart {
    if (chart.reading !== "change") return chart;
    return {...chart, series: chart.series.map((s) => ({...s, values: runningTotals(s.values)}))};
}

/** What a chart's points are, in words: "change per month", "balance at end of month". */
export function chartReading(reading: AccountReading, interval: ReportInterval, running = false): string {
    const noun = INTERVAL_NOUNS[interval] ?? "period";
    if (running && reading === "change") return `running total by ${noun}`;
    return reading === "balance" ? `balance at end of ${noun}` : `change per ${noun}`;
}

/**
 * The muted note beside a chart's heading: how many accounts it draws, and
 * how many it left out past the cap. A lone line gets no legend
 * (`PeriodLineChart`), so the note names its account instead.
 */
export function chartNote(chart: AccountChart): string {
    if (chart.series.length === 1 && chart.available === 1) return chart.series[0]!.name;
    if (chart.series.length < chart.available) return `showing the ${chart.series.length} largest of ${chart.available} accounts`;
    return `${chart.available} accounts`;
}

/** Whether the chart shows at all: one commodity chosen, and more than one period to draw across. */
export function chartShown(commodity: string | null, report: AccountReport): boolean {
    return commodity !== null && report.periods.length > 1;
}

/**
 * The unit an axis tick carries. A symbol ($, €) stays beside the number; a
 * word unit (line, commit, EUR) is named by the heading instead, so the left
 * axis holds "250K" rather than a clipped "250K line".
 */
export function axisUnit(commodity: string): string {
    return /^\p{L}{2,}/u.test(commodity) ? "" : commodity;
}
