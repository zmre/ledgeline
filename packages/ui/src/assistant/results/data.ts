// The results pane's arithmetic-free logic (plan 49 §6.2): sorting a dataset's
// rows exactly, and turning a view spec into what a chart draws.
//
// The model names columns; it never supplies a value. Every plotted number is
// read here from the engine's exact `{m, p}` quantity, and a column that can't
// be plotted honestly (several commodities in one cell, or different
// commodities down one column) is refused with a sentence rather than drawn
// as one commodity.

import {cmp, toNumber} from "#ui/money/dec.js";
import type {AmountCell, ChartKind, ColumnKind, DatasetCell, DatasetColumn, ViewSpec} from "../types";

export type SortDirection = "asc" | "desc";

const isAmount = (cell: DatasetCell): cell is AmountCell => typeof cell === "object" && cell !== null;

/**
 * Compare two cells of one column, empty last. Amounts compare exactly (the
 * scaled BigInt `cmp`), never through a float; a single-commodity amount sorts
 * before a mixed one, which sorts by its display text.
 */
export function compareCells(a: DatasetCell, b: DatasetCell, kind: ColumnKind): number {
    if (a === null || b === null) return a === b ? 0 : a === null ? 1 : -1;
    if (kind === "amount" && isAmount(a) && isAmount(b)) {
        const single = (cell: AmountCell) => cell.amounts.length <= 1;
        if (single(a) && single(b)) {
            const qa = a.amounts[0]?.qty ?? {m: 0n, p: 0};
            const qb = b.amounts[0]?.qty ?? {m: 0n, p: 0};
            return cmp(qa, qb) || (a.amounts[0]?.commodity ?? "").localeCompare(b.amounts[0]?.commodity ?? "");
        }
        if (single(a) !== single(b)) return single(a) ? -1 : 1;
        return a.display.localeCompare(b.display);
    }
    if (typeof a === "number" && typeof b === "number") return a - b;
    return String(a).localeCompare(String(b), undefined, {numeric: kind === "date" ? false : true});
}

/** `rows` sorted by column `index` (stable; empty cells last in both directions). Never mutates. */
export function sortRows<T extends readonly DatasetCell[]>(rows: readonly T[], index: number, kind: ColumnKind, direction: SortDirection): T[] {
    const sign = direction === "asc" ? 1 : -1;
    return rows
        .map((row, at) => ({row, at}))
        .sort((x, y) => {
            const a = x.row[index] ?? null;
            const b = y.row[index] ?? null;
            if (a === null || b === null) return compareCells(a, b, kind) || x.at - y.at;
            return sign * compareCells(a, b, kind) || x.at - y.at;
        })
        .map(({row}) => row);
}

/** Right-aligned, tabular figures: the columns that hold numbers. */
export const isNumericColumn = (kind: ColumnKind): boolean => kind === "amount" || kind === "int";

/** What a table cell shows: an amount's own journal formatting, as-is. */
export function cellText(cell: DatasetCell): string {
    if (cell === null) return "";
    if (isAmount(cell)) return cell.display;
    return String(cell);
}

// ---------------------------------------------------------------------------
// Charts
// ---------------------------------------------------------------------------

/** One x position: its label and a number per series. */
export interface ChartRow {
    x: string;
    values: Record<string, number>;
}

export interface ChartSeries {
    /** The y column's name. */
    key: string;
    /** Its commodity, when an amount column (for axis and tooltip formatting). */
    commodity: string | null;
}

/**
 * What the app's chart component takes (Ledgeline's is `DatasetChart`, drawn
 * with its own chart styling): the kind and the exact series from
 * [`chartData`], and a bindable `container` holding the drawn chart, for the
 * SVG/PNG downloads.
 */
export interface ChartViewProps {
    kind: ChartKind;
    rows: readonly ChartRow[];
    series: readonly ChartSeries[];
    container?: HTMLElement | null;
}

export type ChartData = {ok: true; kind: ChartKind; x: string; rows: ChartRow[]; series: ChartSeries[]} | {ok: false; message: string};

/** The most slices a pie may have (the engine's own limit). */
export const MAX_PIE_SLICES = 8;
/** What a pie with more says: the engine's own guidance. */
export const PIE_TOO_MANY = "A pie takes at most 8 rows. Ask for the top 7 with the rest as other, or for a bar chart.";

/** A cell's plotted number, or why it can't be plotted. */
function plotted(cell: DatasetCell, kind: ColumnKind): {value: number; commodity: string | null} | {error: "mixed" | "text"} {
    if (cell === null) return {value: 0, commodity: null};
    if (kind === "int" && typeof cell === "number") return {value: cell, commodity: null};
    if (kind === "amount" && isAmount(cell)) {
        if (cell.amounts.length > 1) return {error: "mixed"};
        const only = cell.amounts[0];
        return only === undefined ? {value: 0, commodity: null} : {value: toNumber(only.qty), commodity: only.commodity};
    }
    return {error: "text"};
}

/**
 * The rows and series a chart draws for `spec` over `columns`/`rows`, or a
 * sentence saying why it can't be drawn.
 */
export function chartData(columns: readonly DatasetColumn[], rows: readonly (readonly DatasetCell[])[], spec: ViewSpec): ChartData {
    if (spec.kind === "table") return {ok: false, message: "This view is a table."};
    const xIndex = columns.findIndex((c) => c.name === spec.x);
    if (xIndex === -1) return {ok: false, message: `The dataset has no column "${spec.x}".`};
    const yIndexes = spec.y.map((name) => columns.findIndex((c) => c.name === name));
    const missing = spec.y.find((_, i) => yIndexes[i] === -1);
    if (missing !== undefined) return {ok: false, message: `The dataset has no column "${missing}".`};
    if (spec.y.length === 0) return {ok: false, message: "Pick a value column to chart."};
    if (spec.kind === "pie" && spec.y.length !== 1) return {ok: false, message: "A pie takes one amount column."};
    if (spec.kind === "waterfall" && spec.y.length !== 1) return {ok: false, message: "A waterfall takes one amount column."};
    if (spec.kind === "pie" && rows.length > MAX_PIE_SLICES) return {ok: false, message: PIE_TOO_MANY};

    const series: ChartSeries[] = [];
    const out: ChartRow[] = rows.map((row) => ({x: cellText(row[xIndex] ?? null), values: {}}));
    for (const [i, index] of yIndexes.entries()) {
        const column = columns[index];
        if (!isNumericColumn(column.kind)) return {ok: false, message: `"${column.name}" isn't a number column, so it can't be charted.`};
        let commodity: string | null = null;
        for (const [r, row] of rows.entries()) {
            const point = plotted(row[index] ?? null, column.kind);
            if ("error" in point) {
                return {
                    ok: false,
                    message:
                        point.error === "mixed"
                            ? `Can't chart "${column.name}": row ${r + 1} holds several commodities. Ask for one commodity, or for a table.`
                            : `"${column.name}" has a value that isn't a number.`,
                };
            }
            if (point.commodity !== null) {
                if (commodity !== null && commodity !== point.commodity) {
                    return {
                        ok: false,
                        message: `Can't chart "${column.name}": it mixes ${commodity} and ${point.commodity}. Ask for one commodity, or for a table.`,
                    };
                }
                commodity = point.commodity;
            }
            out[r].values[spec.y[i]] = point.value;
        }
        series.push({key: spec.y[i], commodity});
    }
    if (spec.kind === "pie" && out.some((row) => (row.values[spec.y[0]] ?? 0) < 0)) {
        return {ok: false, message: "A pie can't show negative amounts. Ask for a bar chart."};
    }
    return {ok: true, kind: spec.kind, x: spec.x, rows: out, series};
}

// ---------------------------------------------------------------------------
// Charting a result yourself: no model, the same spec `show_chart` makes.
// ---------------------------------------------------------------------------

/** What the chart picker shows for each kind. */
export const CHART_KIND_LABELS: Record<ChartKind, string> = {
    bar: "Bar",
    stacked_bar: "Stacked bar",
    line: "Line",
    area: "Area",
    pie: "Pie",
    waterfall: "Waterfall",
};

/** The kinds that draw exactly one value column (`chartData` refuses more). */
export const SINGLE_VALUE_KINDS: readonly ChartKind[] = ["pie", "waterfall"];

/** A chart the user is choosing: the `ViewSpec` fields, always a chart. */
export interface ChartChoice {
    kind: ChartKind;
    x: string;
    y: string[];
}

/**
 * Where a chart of `columns` starts: the first date or text column across
 * (account counts as text), else the first column; every number column but
 * that one as values; a line over dates, bars over anything else. Null for a
 * dataset with no columns.
 */
export function defaultChartChoice(columns: readonly DatasetColumn[]): ChartChoice | null {
    const x = columns.find((c) => !isNumericColumn(c.kind)) ?? columns[0];
    if (x === undefined) return null;
    const y = columns.filter((c) => c !== x && isNumericColumn(c.kind)).map((c) => c.name);
    return {kind: x.kind === "date" ? "line" : "bar", x: x.name, y};
}

/** `choice` drawn as `kind`; a one-value kind keeps only the first value column. */
export function withChartKind(choice: ChartChoice, kind: ChartKind): ChartChoice {
    return {...choice, kind, y: SINGLE_VALUE_KINDS.includes(kind) ? choice.y.slice(0, 1) : choice.y};
}

/** `choice` across column `x`, which stops being a value column if it was one. */
export function withChartX(choice: ChartChoice, x: string): ChartChoice {
    return {...choice, x, y: choice.y.filter((name) => name !== x)};
}

/**
 * `choice` with value column `name` ticked or unticked, values kept in the
 * dataset's column order. For a one-value kind, ticking one replaces the other.
 */
export function withChartValue(choice: ChartChoice, columns: readonly DatasetColumn[], name: string, on: boolean): ChartChoice {
    if (name === choice.x) return choice;
    if (SINGLE_VALUE_KINDS.includes(choice.kind)) return {...choice, y: on ? [name] : choice.y.filter((n) => n !== name)};
    const picked = new Set(choice.y);
    if (on) picked.add(name);
    else picked.delete(name);
    return {...choice, y: columns.filter((c) => picked.has(c.name)).map((c) => c.name)};
}

/** The view spec a choice makes: the very shape the model's `show_chart` sends. */
export const chartSpec = (choice: ChartChoice): ViewSpec => ({kind: choice.kind, x: choice.x, y: [...choice.y]});

/** One waterfall bar: where it starts and ends, and whether it is a step up, a step down, or the total. */
export interface WaterfallBar {
    x: string;
    start: number;
    end: number;
    delta: number;
    step: "up" | "down" | "total";
}

/** The label of a waterfall's closing bar. */
export const WATERFALL_TOTAL = "Total";

/** A running total of `key` across the rows, each bar from the previous total to the new one, then the total from zero. */
export function waterfall(rows: readonly ChartRow[], key: string): WaterfallBar[] {
    const bars: WaterfallBar[] = [];
    let total = 0;
    for (const row of rows) {
        const delta = row.values[key] ?? 0;
        const start = total;
        total += delta;
        bars.push({x: row.x, start, end: total, delta, step: delta < 0 ? "down" : "up"});
    }
    bars.push({x: WATERFALL_TOTAL, start: 0, end: total, delta: total, step: "total"});
    return bars;
}

/** A filename from a title: letters, digits and dashes, never empty, never a path. */
export function fileStem(title: string): string {
    const stem = title
        .normalize("NFKD")
        .replace(/[\u0300-\u036f]/g, "")
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-+|-+$/g, "")
        .slice(0, 80)
        .replace(/-+$/, "");
    return stem === "" ? "assistant-result" : stem;
}
