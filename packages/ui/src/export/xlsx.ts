// xlsx export, the half every SPA shares (plan 57 R6; it was Ledgeline's
// `web/src/lib/export/xlsx.ts`, which keeps its report-specific builders and
// re-exports these): number formats, exact amounts, title and header rows,
// sheet names, the assistant's dataset workbook, Reporter's tables workbook,
// and the download.
//
// exceljs is loaded via `await import("exceljs")` ONLY: it must never reach an
// app's initial bundle (vite splits it into a lazy chunk), and the import of
// its types below is erased at build time. This package does not declare
// exceljs itself: it resolves from the workspace's hoisted node_modules, and
// an app that uses this module declares exceljs in its own package.json (as
// web/ does), which is what puts it there.
//
// Numbers cross the exact-money display boundary here, but the ROUNDING never
// does: every cell is rounded on the exact `Dec` (half away from zero, the same
// `displayPlaces`/`roundTo` pair the screen uses) and only then converted with
// `toNumber`, so the workbook shows the number the page showed. Handing Excel
// the unrounded float and letting the number format re-round it made the two
// disagree, because that second rounding operates on a BINARY approximation:
// 1005/1e3 is stored as 1.00499999999999989…, which Excel prints as 1.00 while
// the screen prints 1.01.

import type {Workbook, Worksheet} from "exceljs"; // type-only: erased at build time
import type {WireDataset} from "#ui/assistant/types.js";
import {toNumber, type Dec} from "#ui/money/dec.js";
import {displayPlaces, formatDec, MAX_DISPLAY_DECIMALS, roundTo, type AmountStyle} from "#ui/money/format.js";
import {isNative} from "#ui/native/detect.js";
import {share} from "#ui/native/share.js";

/** Commodity → exact quantity (Ledgeline's `MixedAmount`). */
export type MixedAmount = ReadonlyMap<string, Dec>;

export const HEADER_ARGB = "FF1E293B";
export const XLSX_MIME = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/**
 * Commodity characters safe to embed in an Excel number-format code (SEC-13).
 *
 * Deliberately an ALLOWLIST. Commodity strings come from the journal — i.e.
 * user-controlled text — and are interpolated into `styles.xml`, but Excel's
 * number-format grammar has a large, poorly-specified metacharacter set:
 * `;` splits the code into positive/negative/zero/text sections, `\` escapes,
 * `[...]` denotes colours and conditions, `_` and `*` take a padding/repeat
 * argument, and `@` is the text placeholder. Enumerating those (a blocklist)
 * is a losing game; enumerating what a real ticker or currency symbol needs is
 * not. Empty is excluded by `+`, so it falls through to the bare format too.
 *
 * NOTE this is intentionally stricter than strictly necessary. The affix is
 * always emitted inside a quoted literal, and `"` is itself outside the
 * allowlist, so nothing can escape the quotes to reach a metacharacter in the
 * first place. The narrow set is defence in depth against Excel's handling of
 * odd characters *within* a literal, which we cannot test here.
 */
export const SAFE_COMMODITY = /^[A-Za-z0-9$€£¥.]+$/u;

/**
 * Excel number format for a quantity: grouping + the Dec's decimal places
 * (capped at `maxDecimals`, the money cap by default) + commodity affix.
 *
 * A commodity outside `SAFE_COMMODITY` (or empty) yields the bare numeric
 * format with NO affix. That loses the label — e.g. a quoted hledger commodity
 * like `"MY FUND"` prints unlabelled — but a wrong-but-readable cell beats a
 * malformed `styles.xml`, which Excel reports as an unrecoverable-content
 * repair on the whole workbook.
 */
export function numberFormat(commodity: string, places: number, maxDecimals: number = MAX_DISPLAY_DECIMALS): string {
    const shown = Math.max(0, Math.min(places, maxDecimals));
    const base = shown > 0 ? `#,##0.${"0".repeat(shown)}` : "#,##0";
    if (!SAFE_COMMODITY.test(commodity)) return base;
    // Redundant given the allowlist rejects `"`, but kept so that widening the
    // allowlist later cannot silently reintroduce a quote break-out.
    const quoted = `"${commodity.replace(/"/g, '""')}"`;
    // Single-symbol commodities ($ € £ ¥) read best as prefixes; codes (USD, AAPL) as suffixes.
    return commodity.length === 1 ? `${quoted}${base}` : `${base} ${quoted}`;
}

export type Cell = ReturnType<Worksheet["getCell"]>;

/** Ungrouped fixed-point style for the multi-commodity TEXT fallback; `precision` is filled in per Dec. */
const TEXT_STYLE: Omit<AmountStyle, "precision"> = {side: "L", spaced: false, decimalPoint: ".", digitGroups: null};

/**
 * Value + number format for one exact quantity.
 *
 * The Dec is rounded to its displayed places FIRST (exactly, half away from
 * zero) and the format is then pinned to those same places, so Excel has no
 * rounding left to do and cannot disagree with the screen. `maxDecimals` is the
 * money cap for money and MAX_QUANTITY_DECIMALS for unit counts.
 */
export function writeDec(cell: Cell, commodity: string, qty: Dec, maxDecimals: number): void {
    const places = displayPlaces(qty, qty.p, maxDecimals);
    cell.value = toNumber(roundTo(qty, places));
    cell.numFmt = numberFormat(commodity, places, places);
}

/**
 * Commodity-labelled text for a list of exact quantities, e.g. `5 GLD, -2 TSLA`.
 *
 * Formatted from the exact Dec, never `toNumber(...).toFixed(...)` — that rounds
 * the binary double and drifts a cent off the screen's string (FE-6).
 */
export function amountsText(entries: readonly [string, Dec][]): string {
    return entries.map(([commodity, qty]) => `${formatDec(qty, {...TEXT_STYLE, precision: qty.p})} ${commodity}`).join(", ");
}

/** A MixedAmount's commodities, sorted, so a cell's contents never depend on Map insertion order. */
export function sortedEntries(ma: MixedAmount): [string, Dec][] {
    return [...ma.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
}

/** Write a MixedAmount: single-commodity → real number + numFmt; multi → text fallback; empty → 0. */
export function setAmount(cell: Cell, ma: MixedAmount): void {
    const entries = sortedEntries(ma);
    if (entries.length === 1) {
        writeDec(cell, entries[0][0], entries[0][1], MAX_DISPLAY_DECIMALS);
    } else if (entries.length === 0) {
        cell.value = 0;
        cell.numFmt = "#,##0";
    } else {
        cell.value = amountsText(entries);
    }
    cell.alignment = {...cell.alignment, horizontal: "right"};
}

/** A single Dec quantity as a real number + numFmt, right-aligned (setAmount's single-commodity case, sans MixedAmount). */
export function setDec(cell: Cell, commodity: string, qty: Dec, maxDecimals: number = MAX_DISPLAY_DECIMALS): void {
    writeDec(cell, commodity, qty, maxDecimals);
    cell.alignment = {...cell.alignment, horizontal: "right"};
}

export function addTitleRows(ws: Worksheet, meta: {title: string; params: string}, headers: string[]): void {
    ws.getCell(1, 1).value = meta.title;
    ws.getCell(1, 1).font = {bold: true, size: 14};
    ws.getCell(2, 1).value = meta.params;
    ws.getCell(2, 1).font = {italic: true, size: 10, color: {argb: "FF64748B"}};
    // Row 3 stays blank; row 4 is the styled header row.
    headers.forEach((header, i) => {
        const cell = ws.getCell(4, i + 1);
        cell.value = header;
        cell.font = {bold: true, color: {argb: "FFFFFFFF"}};
        cell.fill = {type: "pattern", pattern: "solid", fgColor: {argb: HEADER_ARGB}};
        if (i > 0) cell.alignment = {horizontal: "right"};
    });
    ws.getColumn(1).width = 40;
    for (let i = 2; i <= headers.length; i += 1) ws.getColumn(i).width = 16;
}

export function labelCell(ws: Worksheet, rowIx: number, label: string, indent: number, bold = false): void {
    const cell = ws.getCell(rowIx, 1);
    cell.value = label;
    if (indent > 0) cell.alignment = {indent};
    if (bold) cell.font = {bold: true};
}

// --- Assistant results (plan 49 §6.3) --------------------------------------

/** Characters Excel refuses in a sheet name. */
const SHEET_NAME_FORBIDDEN = /[[\]:*?/\\]/g;

/** A title as a sheet name: Excel's forbidden characters dropped, at most 31 characters, never empty. */
export function sheetName(title: string, fallback = "Result"): string {
    const name = title.replace(SHEET_NAME_FORBIDDEN, " ").replace(/\s+/g, " ").trim().slice(0, 31).trim();
    return name === "" || name.toLowerCase() === "notes" ? fallback : name;
}

/**
 * An assistant dataset as a workbook: one sheet with the table, laid out like
 * the reports' (title, the steps that made it, the header row), and a Notes
 * sheet with the title, provenance, the hledger command and the export date.
 *
 * Amounts go through `setAmount`, the reports' own path: one commodity is a
 * real number with that commodity's format at its places, several are the
 * same text fallback a report cell uses. Whole numbers are numbers; text,
 * dates and accounts are text.
 */
export async function buildDatasetWorkbook(dataset: DatasetForExport, meta: {exported: string}): Promise<Workbook> {
    const {Workbook: ExcelWorkbook} = await import("exceljs");
    const workbook = new ExcelWorkbook();
    const ws = workbook.addWorksheet(sheetName(dataset.title));
    addTitleRows(
        ws,
        {title: dataset.title, params: dataset.provenance.join(" → ")},
        dataset.columns.map((column) => column.name)
    );
    ws.views = [{state: "frozen", ySplit: 4}];
    dataset.columns.forEach((column, c) => {
        const header = ws.getCell(4, c + 1);
        header.alignment = {horizontal: column.kind === "amount" || column.kind === "int" ? "right" : "left"};
    });
    dataset.rows.forEach((row, r) => {
        row.forEach((value, c) => {
            const cell = ws.getCell(5 + r, c + 1);
            if (value === null) return;
            if (typeof value === "object") {
                setAmount(cell, new Map(value.amounts.map(({commodity, qty}) => [commodity, qty] as [string, Dec])));
            } else if (typeof value === "number") {
                cell.value = value;
                cell.numFmt = "0";
                cell.alignment = {horizontal: "right"};
            } else {
                cell.value = value;
            }
        });
    });

    const notes = workbook.addWorksheet("Notes");
    notes.getColumn(1).width = 18;
    notes.getColumn(2).width = 100;
    const note = (label: string, text: string): void => {
        const row = notes.addRow([label, text]);
        row.getCell(1).font = {bold: true};
    };
    note("Title", dataset.title);
    dataset.provenance.forEach((step, i) => note(i === 0 ? "Made by" : `Step ${i + 1}`, step));
    if (dataset.command !== null) note("hledger command", dataset.command);
    note("Rows", String(dataset.rows.length));
    if (dataset.truncated) note("Note", "The assistant cut this result short when it made it.");
    note("Exported", meta.exported);
    note("From", "Made by Ledgeline's assistant from your books.");
    return workbook;
}

/**
 * A dataset as .xlsx, downloaded as `file`: the assistant results pane's
 * Export (`ResultsPane`'s default, plan 57 R6), stamped with the local time.
 */
export async function exportDatasetXlsx(dataset: DatasetForExport, file: string): Promise<void> {
    await downloadWorkbook(await buildDatasetWorkbook(dataset, {exported: new Date().toLocaleString()}), file);
}

/** What `buildDatasetWorkbook` needs of a dataset: its rows, every one, and how it was made. */
export interface DatasetForExport {
    title: WireDataset["title"];
    columns: WireDataset["columns"];
    rows: WireDataset["rows"];
    provenance: WireDataset["provenance"];
    command: WireDataset["command"];
    truncated: WireDataset["truncated"];
}

/**
 * Serialize the workbook and trigger a browser download (Blob + anchor). In
 * the iOS app (plan 42) a web view cannot complete an `<a download>`, so the
 * bytes go to the native share sheet instead.
 */
export async function downloadWorkbook(workbook: Workbook, filename: string): Promise<void> {
    const buffer = await workbook.xlsx.writeBuffer();
    if (isNative()) {
        share(filename, XLSX_MIME, buffer as ArrayBuffer);
        return;
    }
    const blob = new Blob([buffer as ArrayBuffer], {type: XLSX_MIME});
    const url = URL.createObjectURL(blob);
    try {
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = filename;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
    } finally {
        URL.revokeObjectURL(url);
    }
}

// --- Report tables (Ledgeline Reporter, plan 57 §4.2) ------------------------

/**
 * One cell of a table sheet: text, a plain number, a number with its Excel
 * format (`numberFormat`, so a journal's commodity never reaches the format
 * unchecked), or empty.
 */
export type XlsxCell = string | number | null | {value: number; format: string};

/** One table as a sheet: its header row and its rows (`strong`: a total, bold; `depth`: column A's indent). */
export interface TableSheet {
    name: string;
    header: string[];
    rows: {cells: XlsxCell[]; strong?: boolean; depth?: number | null}[];
}

/** The workbook's first sheet: a title and label/value lines (period, journal, when). */
export interface CoverSheet {
    title: string;
    rows: [label: string, value: string][];
}

/** The longest sheet name Excel takes. */
const MAX_SHEET_NAME = 31;

/** `title` as a sheet name not yet in `taken` (compared case-insensitively, as Excel does): " (2)", " (3)"… until it is free. */
export function uniqueSheetName(title: string, taken: Set<string>, fallback = "Table"): string {
    const base = sheetName(title, fallback);
    let name = base;
    for (let n = 2; taken.has(name.toLowerCase()); n += 1) {
        const suffix = ` (${n})`;
        name = base.slice(0, MAX_SHEET_NAME - suffix.length).trimEnd() + suffix;
    }
    taken.add(name.toLowerCase());
    return name;
}

/** A number format a caller handed in, kept only when it is one `numberFormat` could have made. */
function safeFormat(format: string): string | null {
    return /^(?:"[A-Za-z0-9$€£¥.]+")?#,##0(?:\.0+)?(?: "[A-Za-z0-9$€£¥.]+")?$/u.test(format) ? format : null;
}

function writeTableCell(cell: Cell, value: XlsxCell): void {
    if (value === null) return;
    if (typeof value === "string") {
        cell.value = value;
    } else if (typeof value === "number") {
        cell.value = value;
        cell.alignment = {horizontal: "right"};
    } else {
        cell.value = value.value;
        const format = safeFormat(value.format);
        if (format !== null) cell.numFmt = format;
        cell.alignment = {horizontal: "right"};
    }
}

/**
 * Report tables as a workbook (Reporter's Excel export): a "Cover" sheet with
 * the title and the label/value lines, then one sheet per table, named after
 * it (deduplicated), each with the header row styled as Ledgeline's reports
 * are, total rows bold and nested rows indented.
 */
export async function buildTablesWorkbook(cover: CoverSheet, sheets: TableSheet[]): Promise<Workbook> {
    const {Workbook: ExcelWorkbook} = await import("exceljs");
    const workbook = new ExcelWorkbook();
    const taken = new Set<string>(["cover"]);
    const front = workbook.addWorksheet("Cover");
    front.getColumn(1).width = 18;
    front.getColumn(2).width = 80;
    front.getCell(1, 1).value = cover.title;
    front.getCell(1, 1).font = {bold: true, size: 14};
    cover.rows.forEach(([label, value], i) => {
        const labelCellRef = front.getCell(3 + i, 1);
        labelCellRef.value = label;
        labelCellRef.font = {bold: true};
        front.getCell(3 + i, 2).value = value;
    });
    for (const sheet of sheets) {
        const ws = workbook.addWorksheet(uniqueSheetName(sheet.name, taken));
        sheet.header.forEach((header, i) => {
            const cell = ws.getCell(1, i + 1);
            cell.value = header;
            cell.font = {bold: true, color: {argb: "FFFFFFFF"}};
            cell.fill = {type: "pattern", pattern: "solid", fgColor: {argb: HEADER_ARGB}};
            if (i > 0) cell.alignment = {horizontal: "right"};
        });
        ws.views = [{state: "frozen", ySplit: 1}];
        ws.getColumn(1).width = 40;
        for (let i = 2; i <= Math.max(sheet.header.length, 1); i += 1) ws.getColumn(i).width = 16;
        sheet.rows.forEach((row, r) => {
            row.cells.forEach((value, c) => {
                const cell = ws.getCell(2 + r, c + 1);
                writeTableCell(cell, value);
                if (row.strong === true) cell.font = {bold: true};
                const depth = row.depth ?? 0;
                if (c === 0 && depth > 0) cell.alignment = {...cell.alignment, indent: Math.min(depth, 15)};
            });
        });
    }
    return workbook;
}

/** Build the tables workbook and download it (the share sheet on iOS). */
export async function exportTablesXlsx(cover: CoverSheet, sheets: TableSheet[], filename: string): Promise<void> {
    await downloadWorkbook(await buildTablesWorkbook(cover, sheets), filename);
}
