// A report block's text grid (reporter-core's `Grid`) as an Excel sheet:
// amounts go in as numbers with their commodity's format, everything else as
// text.
import {numberFormat, type TableSheet, type XlsxCell} from "#ui/export/xlsx.js";

/** One cell of a block's text grid; amounts carry their exact quantity. */
export interface GridCell {
    text: string;
    quantity?: string;
    commodity?: string;
    precision?: number;
}

export interface GridRow {
    cells: GridCell[];
    strong: boolean;
    depth: number | null;
}

export interface Grid {
    header: string[];
    rows: GridRow[];
}

/** One grid cell for the workbook: a number when it is an exact single amount. */
export function cellValue(cell: GridCell): XlsxCell {
    if (cell.quantity === undefined) return cell.text === "" ? null : cell.text;
    const value = Number(cell.quantity);
    if (!Number.isFinite(value)) return cell.text;
    return {value, format: numberFormat(cell.commodity ?? "", cell.precision ?? 0, cell.precision ?? 0)};
}

/** `grid` as the sheet `name`. */
export function gridSheet(name: string, grid: Grid): TableSheet {
    return {
        name,
        header: grid.header,
        rows: grid.rows.map((row) => ({cells: row.cells.map(cellValue), strong: row.strong, depth: row.depth})),
    };
}
