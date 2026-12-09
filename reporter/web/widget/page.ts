// What the widget reads from an MBR report page: its globals (frontmatter,
// file path) and its claimed `ledgeline-report` fences, in document order.

import {slideAdvance} from "./slideshow";

export const FENCE_LANGUAGE = "ledgeline-report";

export interface PageInfo {
    /** The report's root-relative path (`reports/health.md`). */
    path: string;
    /** Whether the note is `type: report`. */
    isReport: boolean;
    /** `slide-advance:` in seconds: the slides play on their own (null: they start paused). */
    slideAdvance: number | null;
}

/**
 * Read MBR's page globals (`<script type="application/json" data-mbr-globals>`).
 * A page carries several: the site config (`__MBR_CONFIG__`) comes first and
 * the note's own (`frontmatter`, `extendedMeta`) after it, so every one is
 * read and merged, later keys winning.
 */
export function pageInfo(doc: Document): PageInfo | null {
    const scripts = Array.from(doc.querySelectorAll("script[data-mbr-globals]"));
    if (scripts.length === 0) return null;
    const g: Record<string, unknown> = {};
    for (const script of scripts) {
        let globals: unknown;
        try {
            globals = JSON.parse(script.textContent ?? "");
        } catch {
            continue;
        }
        if (typeof globals === "object" && globals !== null) Object.assign(g, globals);
    }
    // The page template's block nests them in __MBR_CONFIG__ on some pages;
    // markdown pages put `frontmatter` and `extendedMeta` at the top.
    const frontmatter = (g.frontmatter ?? null) as Record<string, unknown> | null;
    const meta = (g.extendedMeta ?? null) as Record<string, unknown> | null;
    // MBR writes the OS separator: `reports\\health.md` on Windows.
    const path = typeof meta?.filePath === "string" ? meta.filePath.replaceAll("\\", "/") : "";
    const type = frontmatter !== null && typeof frontmatter === "object" ? frontmatter.type : undefined;
    return {
        path,
        isReport: typeof type === "string" && type.trim().toLowerCase() === "report",
        slideAdvance: slideAdvance(frontmatter?.["slide-advance"]),
    };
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
