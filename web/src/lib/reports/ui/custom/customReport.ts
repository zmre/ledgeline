// Reports > Custom (`/api/custom-report`): one block of a report made in
// Ledgeline Reporter, drawn by the engine with Reporter's own code. The page
// never names a file: it asks for reports by the ids the engine hands out.

import type {CoverSheet, TableSheet} from "#ui/export/xlsx.js";
import {gridSheet, type Grid, type GridCell} from "#ui/report/grid.js";
import {ApiShapeError} from "#lib/api/client.js";
import {arr, bool, num, obj, str, strings} from "#lib/api/journalViewDecode.js";

const PROBLEM_KINDS = ["missing", "changed", "noJournal", "needsReporter", "failed"] as const;

/**
 * Why there is nothing drawn: the file is gone, the block isn't in it any
 * more, it names no journal, only hledger can answer it (which Ledgeline
 * doesn't run for a report), or its command or journal has something wrong.
 */
export type ProblemKind = (typeof PROBLEM_KINDS)[number];

export interface ReportProblem {
    readonly kind: ProblemKind;
    readonly message: string;
}

/** A block, drawn. */
export interface ReportBlock {
    readonly title: string;
    /** Reporter's chart, in the theme's colours. */
    readonly svg: string | null;
    /** Its table or its template's text, sanitised by the engine. */
    readonly html: string | null;
    readonly htmlFirst: boolean;
    readonly alt: string;
    /** The figures behind it, for the workbook; null for a template. */
    readonly grid: Grid | null;
    readonly warnings: readonly string[];
    readonly notes: readonly string[];
    readonly problem: ReportProblem | null;
}

/** The block chosen for these books. */
export interface ShownReport {
    /** The report's title. */
    readonly report: string;
    readonly file: string;
    readonly title: string;
    /** The journals it reads, when they aren't the open one. */
    readonly journals: readonly string[] | null;
    /** What it reads from outside its folder, in a sentence. */
    readonly notice: string | null;
    readonly problem: ReportProblem | null;
    readonly block: ReportBlock | null;
}

/** `GET /api/custom-report`. */
export interface CustomReport {
    /** Whether there is a file picker to browse with (the desktop app). */
    readonly canBrowse: boolean;
    /** Whether Reporter can be opened from here (the desktop app). */
    readonly canOpen: boolean;
    /** Null until something is chosen. */
    readonly shown: ShownReport | null;
}

/** A report to choose from. */
export interface ListedReport {
    readonly id: string;
    readonly title: string;
    readonly file: string;
}

export interface ReportList {
    readonly reports: readonly ListedReport[];
    /** The folder is too big to look through all of it. */
    readonly truncated: boolean;
}

export interface ReportBlocks {
    readonly title: string;
    readonly blocks: readonly {readonly index: number; readonly title: string}[];
}

// --- Decoding ----------------------------------------------------------------

const optional = <T>(raw: unknown, decode: (raw: unknown) => T): T | null => (raw === null || raw === undefined ? null : decode(raw));

function decodeProblem(raw: unknown): ReportProblem {
    const problem = obj(raw, "report problem");
    const kind = PROBLEM_KINDS.find((known) => known === problem.kind);
    if (kind === undefined) throw new ApiShapeError(`report problem: unknown kind ${JSON.stringify(problem.kind)}`);
    return Object.freeze({kind, message: str(problem.message, "report problem message")});
}

function decodeCell(raw: unknown): GridCell {
    const cell = obj(raw, "grid cell");
    return {
        text: str(cell.text, "grid cell text"),
        quantity: optional(cell.quantity, (q) => str(q, "grid cell quantity")) ?? undefined,
        commodity: optional(cell.commodity, (c) => str(c, "grid cell commodity")) ?? undefined,
        precision: optional(cell.precision, (p) => num(p, "grid cell precision")) ?? undefined,
    };
}

function decodeGrid(raw: unknown): Grid {
    const grid = obj(raw, "grid");
    return {
        header: [...strings(grid.header, "grid header")],
        rows: arr(grid.rows, "grid rows").map((rawRow) => {
            const row = obj(rawRow, "grid row");
            return {
                cells: arr(row.cells, "grid row cells").map(decodeCell),
                strong: bool(row.strong, "grid row strong"),
                depth: optional(row.depth, (d) => num(d, "grid row depth")),
            };
        }),
    };
}

/** `POST /api/custom-report/preview`. */
export function decodeReportBlock(raw: unknown): ReportBlock {
    const block = obj(raw, "report block");
    return Object.freeze({
        title: str(block.title, "report block title"),
        svg: optional(block.svg, (s) => str(s, "report block svg")),
        html: optional(block.html, (h) => str(h, "report block html")),
        htmlFirst: bool(block.htmlFirst, "report block htmlFirst"),
        alt: str(block.alt, "report block alt"),
        grid: optional(block.grid, decodeGrid),
        warnings: strings(block.warnings, "report block warnings"),
        notes: strings(block.notes, "report block notes"),
        problem: optional(block.problem, decodeProblem),
    });
}

function decodeShown(raw: unknown): ShownReport {
    const shown = obj(raw, "custom report");
    return Object.freeze({
        report: str(shown.report, "custom report name"),
        file: str(shown.file, "custom report file"),
        title: str(shown.title, "custom report title"),
        journals: optional(shown.journals, (j) => strings(j, "custom report journals")),
        notice: optional(shown.notice, (n) => str(n, "custom report notice")),
        problem: optional(shown.problem, decodeProblem),
        block: optional(shown.block, decodeReportBlock),
    });
}

/** `GET /api/custom-report`. */
export function decodeCustomReport(raw: unknown): CustomReport {
    const body = obj(raw, "custom report answer");
    return Object.freeze({
        canBrowse: bool(body.canBrowse, "custom report canBrowse"),
        canOpen: bool(body.canOpen, "custom report canOpen"),
        shown: optional(body.shown, decodeShown),
    });
}

function decodeListed(raw: unknown): ListedReport {
    const report = obj(raw, "listed report");
    return Object.freeze({
        id: str(report.id, "listed report id"),
        title: str(report.title, "listed report title"),
        file: str(report.file, "listed report file"),
    });
}

/** `GET /api/custom-report/reports`. */
export function decodeReportList(raw: unknown): ReportList {
    const body = obj(raw, "report list");
    return Object.freeze({
        reports: Object.freeze(arr(body.reports, "report list reports").map(decodeListed)),
        truncated: bool(body.truncated, "report list truncated"),
    });
}

/** `POST /api/custom-report/browse`: the picked report, or null when the user cancelled. */
export function decodeBrowsedReport(raw: unknown): ListedReport | null {
    return optional(obj(raw, "browsed report").report, decodeListed);
}

/** `POST /api/custom-report/blocks`. */
export function decodeReportBlocks(raw: unknown): ReportBlocks {
    const body = obj(raw, "report blocks");
    return Object.freeze({
        title: str(body.title, "report blocks title"),
        blocks: Object.freeze(
            arr(body.blocks, "report blocks").map((rawBlock) => {
                const block = obj(rawBlock, "report blocks entry");
                return Object.freeze({index: num(block.index, "report blocks index"), title: str(block.title, "report blocks title")});
            })
        ),
    });
}

/** `POST /api/custom-report/choose`: why the choice lasts only until Ledgeline quits, or null when it is remembered. */
export function decodeChosen(raw: unknown): string | null {
    return optional(obj(raw, "chosen report").kept, (kept) => str(kept, "chosen report kept"));
}

// --- Showing and exporting ---------------------------------------------------

const escapeText = (text: string): string => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

/** Whether the chart carries `title` itself, so a heading above it would say it twice: its `<title>` is then the block's. */
export function drawsTitle(block: ReportBlock): boolean {
    return block.svg !== null && block.svg.includes(`>${escapeText(block.title)}</title>`);
}

/** What the workbook holds: the block's figures, and a cover that says where they are from. Null when it has no table. */
export function customWorkbook(shown: ShownReport, exported: Date): {cover: CoverSheet; sheets: TableSheet[]; filename: string} | null {
    const grid = shown.block?.grid ?? null;
    if (grid === null) return null;
    const rows: [string, string][] = [
        ["Report", `${shown.report} (${shown.file})`],
        ...(shown.journals === null ? [] : [["Journals", shown.journals.join(", ")] as [string, string]]),
        ["Exported", exported.toLocaleString()],
    ];
    const slug = shown.title
        .toLowerCase()
        .replaceAll(/[^\p{L}\p{N}]+/gu, "-")
        .replaceAll(/^-+|-+$/g, "")
        .slice(0, 60);
    return {cover: {title: shown.title, rows}, sheets: [gridSheet(shown.title, grid)], filename: `${slug === "" ? "report" : slug}.xlsx`};
}
