// The layout editor's client (`/api/editor/layout*`, plan 58 E).
import {requestJson} from "../api.js";
import {isSaved, type Saved} from "../editor/types.js";
import type {Assignment, Layout, SectionInfo} from "./model.js";

/** A report's layout as the editor opens it. */
export interface LayoutSource {
    path: string;
    revision: string;
    /** The `grid-template` text, or null without one. */
    template: string | null;
    gap: string | null;
    /** The layout to draw; null when there's no template or it can't be drawn. */
    layout: Layout | null;
    /** Why the template can't be drawn. */
    undrawable: string | null;
    /** The compact text the current layout writes. */
    compact: string | null;
    sections: SectionInfo[];
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isString = (v: unknown): v is string => typeof v === "string";
const isStringOrNull = (v: unknown): boolean => v === null || typeof v === "string";

export function isLayout(v: unknown): v is Layout {
    return (
        isObject(v) &&
        Array.isArray(v.columns) &&
        v.columns.every(isString) &&
        Array.isArray(v.rows) &&
        v.rows.every(isString) &&
        Array.isArray(v.areas) &&
        isStringOrNull(v.gap)
    );
}

export function isLayoutSource(v: unknown): v is LayoutSource {
    return (
        isObject(v) &&
        isString(v.path) &&
        isString(v.revision) &&
        isStringOrNull(v.template) &&
        isStringOrNull(v.gap) &&
        isStringOrNull(v.undrawable) &&
        (v.layout === null || isLayout(v.layout)) &&
        Array.isArray(v.sections) &&
        v.sections.every((s) => isObject(s) && typeof s.index === "number" && isString(s.title))
    );
}

const isCompact = (v: unknown): v is {template: string; gap: string | null} => isObject(v) && isString(v.template) && isStringOrNull(v.gap);

export const fetchLayout = (path: string): Promise<LayoutSource> => requestJson("GET", `/api/editor/layout?path=${encodeURIComponent(path)}`, isLayoutSource);

/** The compact text `layout` writes (nothing is saved). */
export const compactTemplate = (layout: Layout): Promise<{template: string; gap: string | null}> =>
    requestJson("POST", "/api/editor/layout/template", isCompact, {layout});

export const saveLayout = (path: string, revision: string, layout: Layout, sections: Assignment): Promise<Saved> =>
    requestJson("PUT", "/api/editor/layout", isSaved, {path, revision, layout, sections});

export const saveRawLayout = (path: string, revision: string, template: string, gap: string | null): Promise<Saved> =>
    requestJson("PUT", "/api/editor/layout", isSaved, {path, revision, raw: {template, gap}});
