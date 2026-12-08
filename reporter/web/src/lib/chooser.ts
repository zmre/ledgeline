// The report chooser's logic (plan 57 §7.1), pure: the locked `type:report`
// chip, the query MBR's search gets, and the list shown for an empty query.
import type {SearchHit} from "./api.js";
import type {ReportSummary} from "./types.js";

/** The facet the chooser starts with, shown as a locked chip. */
export const REPORT_FACET = "type:report";

export interface ChooserState {
    /** Whether the `type:report` chip is on. Backspace in an empty query takes it off. */
    chip: boolean;
    query: string;
    /** `Tab`: only the current report's folder. */
    folderOnly: boolean;
}

/** One row the chooser lists. */
export interface ChooserRow {
    url: string;
    title: string;
    /** The report's path when it is one of the folder's reports. */
    path: string | null;
    detail: string;
}

/** The `q` MBR's search gets. */
export function searchQuery(state: ChooserState): string {
    const query = state.query.trim();
    return state.chip ? `${REPORT_FACET} ${query}`.trim() : query;
}

/** Whether to ask the server: a typed query, or the chip off (every note). */
export function needsSearch(state: ChooserState): boolean {
    return state.query.trim() !== "" || !state.chip;
}

/** Backspace in an empty query removes the chip; otherwise nothing changes. */
export function backspace(state: ChooserState): ChooserState {
    return state.query === "" && state.chip ? {...state, chip: false} : state;
}

/** MBR's folder filter for a report path (`reports/x.md` → `/reports/`), or undefined at the root. */
export function folderOf(path: string | null): string | undefined {
    if (path === null) return undefined;
    const at = path.lastIndexOf("/");
    return at < 0 ? undefined : `/${path.slice(0, at)}/`;
}

/** The empty-query list: recent reports first, then the folder tree's order, each once. */
export function emptyList(reports: readonly ReportSummary[], recents: readonly string[], folder?: string): ChooserRow[] {
    const inFolder = (r: ReportSummary): boolean => folder === undefined || `/${r.folder}/` === folder;
    const byPath = new Map(reports.map((r) => [r.path, r]));
    const ordered: ReportSummary[] = [];
    for (const path of recents) {
        const r = byPath.get(path);
        if (r !== undefined && !ordered.includes(r)) ordered.push(r);
    }
    for (const r of reports) if (!ordered.includes(r)) ordered.push(r);
    return ordered.filter(inFolder).map((r) => ({url: r.url, title: r.title, path: r.path, detail: r.path}));
}

/** Search hits as rows, naming the folder's reports by their paths. */
export function hitRows(hits: readonly SearchHit[], reports: readonly ReportSummary[]): ChooserRow[] {
    const byUrl = new Map(reports.map((r) => [r.url, r]));
    return hits.map((hit) => {
        const report = byUrl.get(hit.url_path) ?? null;
        return {
            url: hit.url_path,
            title: report?.title ?? hit.title ?? hit.url_path,
            path: report?.path ?? null,
            detail: hit.snippet ?? report?.path ?? hit.url_path,
        };
    });
}

/** Move the selection by `delta`, wrapping. */
export function moveSelection(index: number, delta: number, count: number): number {
    if (count === 0) return 0;
    return (((index + delta) % count) + count) % count;
}

/** Recent reports, newest first, at most `max`. */
export function addRecent(recents: readonly string[], path: string, max = 20): string[] {
    return [path, ...recents.filter((p) => p !== path)].slice(0, max);
}
