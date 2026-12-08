// What the widget reads from an MBR report page: its globals (frontmatter,
// file path) and its claimed `ledgeline-report` fences, in document order.

export const FENCE_LANGUAGE = "ledgeline-report";

export interface PageInfo {
    /** The report's root-relative path (`reports/health.md`). */
    path: string;
    /** Whether the note is `type: report`. */
    isReport: boolean;
}

/** Read MBR's page globals (`<script type="application/json" data-mbr-globals>`). */
export function pageInfo(doc: Document): PageInfo | null {
    const script = doc.querySelector("script[data-mbr-globals]");
    if (script === null) return null;
    let globals: unknown;
    try {
        globals = JSON.parse(script.textContent ?? "");
    } catch {
        return null;
    }
    if (typeof globals !== "object" || globals === null) return null;
    const g = globals as Record<string, unknown>;
    // The page template's block nests them in __MBR_CONFIG__ on some pages;
    // markdown pages put `frontmatter` and `extendedMeta` at the top.
    const frontmatter = (g.frontmatter ?? null) as Record<string, unknown> | null;
    const meta = (g.extendedMeta ?? null) as Record<string, unknown> | null;
    const path = typeof meta?.filePath === "string" ? meta.filePath : "";
    const type = frontmatter !== null && typeof frontmatter === "object" ? frontmatter.type : undefined;
    return {path, isReport: typeof type === "string" && type.trim().toLowerCase() === "report"};
}

/** One `ledgeline-report` fence and the element the widget replaces. */
export interface FenceSlot {
    ordinal: number;
    /** `details.mbr-fence-collapsed` when MBR folded the fence, else the `pre`. */
    replace: Element;
    source: string;
}

/** The claimed fences in document order: ordinal = index. */
export function findFences(doc: Document): FenceSlot[] {
    const pres = Array.from(doc.querySelectorAll(`pre[data-mbr-claimed="${FENCE_LANGUAGE}"]`));
    return pres.map((pre, ordinal) => {
        const details = pre.closest("details.mbr-fence-collapsed");
        return {ordinal, replace: details ?? pre, source: pre.textContent ?? ""};
    });
}
