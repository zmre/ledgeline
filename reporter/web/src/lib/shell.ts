// The shell's pure parts: which tab a URL shows, the URLs of
// the tabs, the report breadcrumb, and the Browse drawer's filtered tree.
// No DOM, no state: the layout and its components call these.

import {groupByFolder, type TreeGroup} from "./tree.js";
import type {ReportSummary} from "./types.js";

/** The top bar's tabs, Reports first as the usual starting point; Metrics is the Track area. */
export type Tab = "metrics" | "reports";

export const TABS: readonly {id: Tab; label: string}[] = [
    {id: "reports", label: "Reports"},
    {id: "metrics", label: "Metrics"},
];

/**
 * The tab `params` shows: `?tab=`, else Reports when a report is named,
 * else Reports when the folder has reports and Metrics when it has none.
 * `reports` is null while the folder is still loading (Reports, so a
 * folder with reports never flashes Metrics first).
 */
export function tabOf(params: Pick<URLSearchParams, "get" | "has">, reports: number | null): Tab {
    const asked = params.get("tab");
    if (asked === "metrics" || asked === "reports") return asked;
    if (params.has("report")) return "reports";
    if (params.has("tracker")) return "metrics";
    return reports === 0 ? "metrics" : "reports";
}

/**
 * Where a start that names no page goes: the report viewed last, else (in
 * the phone's app, whose bar has no Browse or Find) Metrics. Null stays.
 */
export function startQuery(last: string | null, native: boolean): {tab: Tab; params: Record<string, string>} | null {
    if (last !== null) return {tab: "reports", params: {report: last}};
    return native ? {tab: "metrics", params: {}} : null;
}

/** The query for `tab` with `params` (`?tab=metrics&tracker=…`). */
export function tabQuery(tab: Tab, params: Record<string, string> = {}): string {
    return `?${new URLSearchParams({tab, ...params}).toString()}`;
}

/** A folder segment of the breadcrumb: its label and the root-relative folder it stands for. */
export interface FolderCrumb {
    label: string;
    folder: string;
}

export interface Breadcrumb {
    /** The report's folders, outermost first; the middle ones folded into one `…` crumb past `max`. */
    folders: FolderCrumb[];
    /** The report's title (the last crumb, not a link). */
    title: string;
}

/**
 * The breadcrumb for `path` (root-relative, `reports/money/q4.md`): one
 * crumb per folder, the first and the last `max - 1` kept when there are
 * more than `max`, the rest folded into a `…` crumb that stands for the
 * deepest folder it hides.
 */
export function breadcrumb(path: string, title: string, max = 3): Breadcrumb {
    const parts = path
        .split("/")
        .slice(0, -1)
        .filter((p) => p !== "");
    const all = parts.map((label, i) => ({label, folder: parts.slice(0, i + 1).join("/")}));
    if (all.length <= max || max < 2) return {folders: all, title};
    const tail = all.slice(all.length - (max - 1));
    const hidden = all[all.length - max];
    return {folders: [all[0], {label: "…", folder: hidden.folder}, ...tail], title};
}

/** `folder` shortened to its last `keep` segments (`…/money/q4`); short ones as they are. */
export function shortFolder(folder: string, keep = 2): string {
    const parts = folder.split("/").filter((p) => p !== "");
    return parts.length <= keep ? parts.join("/") : `…/${parts.slice(-keep).join("/")}`;
}

/** Whether `path` is inside `folder` (`""` is the root, which holds everything). */
export function inFolder(path: string, folder: string): boolean {
    return folder === "" || path.startsWith(`${folder}/`);
}

/**
 * The Browse drawer's tree: the reports under `folder` whose title or path
 * has every word of `query` (any order, any case), grouped by folder.
 */
export function browseGroups(reports: readonly ReportSummary[], query: string, folder = ""): TreeGroup[] {
    const words = query
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
    const matching = reports.filter((r) => {
        if (!inFolder(r.path, folder)) return false;
        const text = `${r.title} ${r.path}`.toLowerCase();
        return words.every((w) => text.includes(w));
    });
    return groupByFolder(matching);
}
