// A report as an Excel workbook (plan 57 §4.2 Export): a cover sheet (title,
// journals, when), then one sheet per block that has a table. Amounts go in
// as numbers with their commodity's format; everything else as text.
import {numberFormat, type CoverSheet, type TableSheet, type XlsxCell} from "#ui/export/xlsx.js";
import type {BlockResult, GridCell, RenderAll} from "./types.js";

/** One grid cell for the workbook: a number when it is an exact single amount. */
export function cellValue(cell: GridCell): XlsxCell {
    if (cell.quantity === undefined) return cell.text === "" ? null : cell.text;
    const value = Number(cell.quantity);
    if (!Number.isFinite(value)) return cell.text;
    return {value, format: numberFormat(cell.commodity ?? "", cell.precision ?? 0, cell.precision ?? 0)};
}

/** A block's sheet name: its name for people (`title=`, the heading above it, its command), else its table's title, else "Block N". */
export function blockSheetTitle(block: BlockResult): string {
    if (block.title !== undefined && block.title.trim() !== "") return block.title;
    const title = block.table?.title;
    return typeof title === "string" && title.trim() !== "" ? title : `Block ${block.ordinal + 1}`;
}

/** The blocks' tables as sheets; blocks without a grid (errors) are left out. */
export function blockSheets(blocks: readonly BlockResult[]): TableSheet[] {
    return blocks.flatMap((block) =>
        block.grid === null
            ? []
            : [
                  {
                      name: blockSheetTitle(block),
                      header: block.grid.header,
                      rows: block.grid.rows.map((row) => ({cells: row.cells.map(cellValue), strong: row.strong, depth: row.depth})),
                  },
              ]
    );
}

/** The cover sheet. `exported` is the caller's clock (local, readable). */
export function coverSheet(rendered: RenderAll, journals: readonly string[], exported: string): CoverSheet {
    const rows: [string, string][] = [
        ["Report", rendered.path],
        ["Journals", journals.join(", ")],
        ["Exported", exported],
    ];
    if (rendered.notice !== null) rows.push(["Note", rendered.notice]);
    const failed = rendered.blocks.filter((b) => b.error !== null);
    for (const block of failed) rows.push([blockSheetTitle(block), `not exported: ${block.error}`]);
    return {title: rendered.title, rows};
}

/** `health.md` → `health.xlsx`. */
export function workbookName(path: string): string {
    const base = path.split("/").pop() ?? "report";
    return `${base.replace(/\.(md|markdown)$/i, "") || "report"}.xlsx`;
}
