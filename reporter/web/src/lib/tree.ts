// The sidebar's folder tree, from the folder's report list (sorted by path).
import type {ReportSummary} from "./types.js";

export interface TreeGroup {
    folder: string;
    reports: ReportSummary[];
}

/** Reports grouped by folder, root first, folders in path order. */
export function groupByFolder(reports: readonly ReportSummary[]): TreeGroup[] {
    const groups = new Map<string, ReportSummary[]>();
    for (const r of [...reports].sort((a, b) => a.path.localeCompare(b.path))) {
        const list = groups.get(r.folder) ?? [];
        list.push(r);
        groups.set(r.folder, list);
    }
    return [...groups.entries()].sort(([a], [b]) => (a === "" ? -1 : b === "" ? 1 : a.localeCompare(b))).map(([folder, list]) => ({folder, reports: list}));
}

/** The reports in sidebar order (what H/L and j/k walk). */
export function treeOrder(reports: readonly ReportSummary[]): ReportSummary[] {
    return groupByFolder(reports).flatMap((g) => g.reports);
}

/** The report `delta` steps from `path` in tree order, or null at either end. */
export function neighbour(reports: readonly ReportSummary[], path: string | null, delta: number): ReportSummary | null {
    const order = treeOrder(reports);
    if (order.length === 0) return null;
    const at = path === null ? -1 : order.findIndex((r) => r.path === path);
    if (at < 0) return delta > 0 ? order[0] : order[order.length - 1];
    return order[at + delta] ?? null;
}
