// The server's shapes (ledgeline-reporter's API, plan 57 §4.2). Kept in one
// place so the SPA and the widget read the same contract.

export type View = "document" | "dashboard" | "slides";

export const VIEWS: readonly View[] = ["dashboard", "document", "slides"];

export const isView = (value: unknown): value is View => typeof value === "string" && (VIEWS as readonly string[]).includes(value);

/** One report in the open folder (`GET /api/folder`). */
export interface ReportSummary {
    /** Root-relative markdown path, `reports/health.md`. */
    path: string;
    title: string;
    /** The MBR page, `/reports/health/`. */
    url: string;
    view: View;
    /** The folder it is in, `""` at the root. */
    folder: string;
}

export type Folder =
    | {open: false}
    | {
          open: true;
          name: string;
          root: string;
          reports: ReportSummary[];
          problems: string[];
          /** `ledgeline.toml [reporter] remember-last-report`: reopen the report viewed last. */
          rememberLastReport?: boolean;
      };

/** One block of a report (`GET /api/report`). */
export interface BlockInfo {
    id: string;
    ordinal: number;
    line: number;
    source: string;
    /** The hledger command line to copy; null for Reporter's own commands. */
    command: string | null;
    native: boolean;
    error: string | null;
    /** A name for people: its `title=`, the heading above it, or its command. */
    title?: string;
}

export interface ReportDetail {
    path: string;
    title: string;
    url: string;
    view: View;
    defaultView: View;
    journals: string[];
    outside: string[];
    blocks: BlockInfo[];
    warnings: string[];
    problems: string[];
    /** MERGE SEAM (B): no journal named or found (plan 58 B). */
    noJournal?: boolean;
    /** `journal:` entries starting with `/` (they depend on the folder opened). */
    rootJournals?: string[];
}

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

/** A rendered block (`POST /api/blocks/render`, `render-all`). */
export interface BlockResult {
    id: string;
    ordinal: number;
    /** The same inputs give the same string: swap the DOM only when it changes. */
    generation: string;
    svg: string | null;
    html: string | null;
    /** The first display is a table or template: its HTML goes above the charts. */
    htmlFirst?: boolean;
    /** A name for people (see BlockInfo.title). */
    title?: string;
    /** `fill=yes`: grow to the dashboard cell's spare height (the widget asks again). */
    fill?: boolean;
    alt: string;
    table: Record<string, unknown> | null;
    grid: Grid | null;
    warnings: string[];
    command: string | null;
    native: boolean;
    error: string | null;
    /** What it waits for instead of failing: `"journal"` (plan 58 D8). */
    needs?: string | null;
}

export interface RenderAll {
    path: string;
    title: string;
    blocks: BlockResult[];
    notice: string | null;
    problems: string[];
}

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;
const isString = (value: unknown): value is string => typeof value === "string";
const isStrings = (value: unknown): value is string[] => Array.isArray(value) && value.every(isString);

export function isBlockResult(value: unknown): value is BlockResult {
    return (
        isObject(value) &&
        isString(value.id) &&
        typeof value.ordinal === "number" &&
        isString(value.generation) &&
        (value.svg === null || isString(value.svg)) &&
        (value.html === null || isString(value.html)) &&
        isStrings(value.warnings) &&
        (value.error === null || isString(value.error))
    );
}

export function isRenderAll(value: unknown): value is RenderAll {
    return isObject(value) && isString(value.path) && Array.isArray(value.blocks) && value.blocks.every(isBlockResult);
}

export function isFolder(value: unknown): value is Folder {
    if (!isObject(value) || typeof value.open !== "boolean") return false;
    if (!value.open) return true;
    return isString(value.name) && Array.isArray(value.reports);
}

export function isReportDetail(value: unknown): value is ReportDetail {
    return isObject(value) && isString(value.path) && isString(value.url) && Array.isArray(value.blocks);
}
