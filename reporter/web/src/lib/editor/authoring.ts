// Report authoring's pure helpers: the file name a title
// suggests, the journal checklist's filter and defaults, the folder a new
// report goes in, and a rename's target path.

/**
 * A file name for a report titled `title`: lower case, words joined by
 * hyphens, `.md`; `report.md` when nothing is left. The same rule as
 * reporter-core's `file_name_for`, so the dialog shows what the server would
 * pick.
 */
export function fileNameFor(title: string): string {
    const slug = title
        .toLowerCase()
        .replace(/[^\p{L}\p{N}]/gu, "-")
        .split("-")
        .filter((s) => s !== "")
        .join("-");
    const cut = [...slug].slice(0, 60).join("").replace(/-+$/, "");
    return cut === "" ? "report.md" : `${cut}.md`;
}

/** `name` with `.md`, as the server will write it. */
export function withMd(name: string): string {
    const trimmed = name.trim();
    return /\.md$/i.test(trimmed) ? trimmed : `${trimmed}.md`;
}

/** Journals whose path contains every word of `query` (any order, case-insensitive). */
export function filterJournals(journals: readonly string[], query: string): string[] {
    return matching(journals, query, (journal) => journal);
}

/** The ticks a checklist starts with: `preferred` (the report's own, else the folder's main) that are offered. */
export function initialTicks(offered: readonly string[], preferred: readonly string[]): string[] {
    return preferred.filter((p) => offered.includes(p));
}

/** `ticked` with `journal` toggled, in the order the list offers them. */
export function toggleTick(offered: readonly string[], ticked: readonly string[], journal: string): string[] {
    const next = ticked.includes(journal) ? ticked.filter((t) => t !== journal) : [...ticked, journal];
    return [...next].sort((a, b) => indexOr(offered, a) - indexOr(offered, b));
}

function indexOr(list: readonly string[], item: string): number {
    const i = list.indexOf(item);
    return i < 0 ? Number.MAX_SAFE_INTEGER : i;
}

/** Where a new report goes: the current report's folder, else `reports/` when it exists, else the root. */
export function defaultFolder(current: string | null, folders: readonly string[]): string {
    if (current !== null) return current;
    return folders.includes("reports") ? "reports" : "";
}

/** A report's root-relative path from a folder and a file name. */
export function joinPath(folder: string, name: string): string {
    const dir = folder.replace(/^\/+|\/+$/g, "");
    return dir === "" ? withMd(name) : `${dir}/${withMd(name)}`;
}

/** A path's folder (`""` at the root) and file name. */
export function splitPath(path: string): {folder: string; name: string} {
    const at = path.lastIndexOf("/");
    return at < 0 ? {folder: "", name: path} : {folder: path.slice(0, at), name: path.slice(at + 1)};
}

/**
 * Folders shown in a picker: long paths collapse to their last segments
 * (the full path stays in the title).
 */
export function shortFolder(folder: string, keep = 2): string {
    if (folder === "") return "(top of the folder)";
    const parts = folder.split("/");
    return parts.length <= keep ? folder : `…/${parts.slice(-keep).join("/")}`;
}

/** The `items` whose text contains every word of `query` (any order, case-insensitive). */
export function matching<T>(items: readonly T[], query: string, text: (item: T) => string): T[] {
    const words = query
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
    return items.filter((item) => {
        const held = text(item).toLowerCase();
        return words.every((w) => held.includes(w));
    });
}
