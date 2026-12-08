// The block editor's client (`/api/editor/*`, plan 57 §7).
import {requestJson} from "../api.js";
import {
    isBuilt,
    isCreated,
    isInspected,
    isNewOptions,
    isPivots,
    isReportSource,
    isSaved,
    isSchema,
    isThumbnails,
    isTrackerBlocks,
    type Built,
    type Inspected,
    type NewOptions,
    type Pivots,
    type ReportSource,
    type Saved,
    type Schema,
    type SourceForm,
    type Thumbnails,
    type TrackerBlock,
} from "./types.js";
import {isBlockResult, type BlockResult} from "../types.js";

const q = (path: string): string => encodeURIComponent(path);

let schema: Promise<Schema> | null = null;

/** The builder's schema, asked for once. */
export function fetchSchema(): Promise<Schema> {
    schema ??= requestJson<Schema>("GET", "/api/editor/schema", isSchema).catch((error: unknown) => {
        schema = null;
        throw error;
    });
    return schema;
}

export const fetchSource = (path: string): Promise<ReportSource> => requestJson("GET", `/api/editor/report?path=${q(path)}`, isReportSource);

export const saveSource = (path: string, text: string, revision: string): Promise<Saved> =>
    requestJson("PUT", "/api/editor/report", isSaved, {path, text, revision});

export const inspect = (path: string, body: string): Promise<Inspected> => requestJson("POST", "/api/editor/inspect", isInspected, {path, body});

export const buildSource = (form: SourceForm): Promise<Built> => requestJson("POST", "/api/editor/source", isBuilt, {form});

export const preview = (path: string, id: string | null, body: string, width?: number): Promise<BlockResult> =>
    requestJson("POST", "/api/editor/preview", isBlockResult, {path, id, body, width});

export const thumbnails = (path: string, id: string | null, body: string): Promise<Thumbnails> =>
    requestJson("POST", "/api/editor/thumbnails", isThumbnails, {path, id, body, width: 240});

export const saveBlock = (path: string, id: string, body: string, revision: string): Promise<Saved> =>
    requestJson("PUT", "/api/editor/block", isSaved, {path, id, body, revision});

export const addBlock = (path: string, after: string | null, body: string, revision: string): Promise<Saved> =>
    requestJson("POST", "/api/editor/block", isSaved, {path, after, body, revision});

export const deleteBlock = (path: string, id: string, revision: string): Promise<Saved> =>
    requestJson("POST", "/api/editor/block/delete", isSaved, {path, id, revision});

export const moveBlock = (path: string, id: string, direction: "up" | "down", revision: string): Promise<Saved> =>
    requestJson("POST", "/api/editor/block/move", isSaved, {path, id, direction, revision});

export const fetchNewOptions = (path: string | null): Promise<NewOptions> =>
    requestJson("GET", path === null ? "/api/editor/new" : `/api/editor/new?path=${q(path)}`, isNewOptions);

export const createReport = (body: {
    kind: "preset" | "gallery" | "starter";
    id: string;
    title?: string;
    folder?: string;
    path?: string;
}): Promise<{path: string}> => requestJson("POST", "/api/editor/new", isCreated, body);

export const duplicateReport = (path: string): Promise<{path: string}> => requestJson("POST", "/api/editor/duplicate", isCreated, {path});

export const fetchTrackerBlocks = (path: string | null): Promise<TrackerBlock[]> =>
    requestJson("GET", path === null ? "/api/editor/trackers" : `/api/editor/trackers?path=${q(path)}`, isTrackerBlocks);

export const fetchPivots = (path: string): Promise<Pivots> => requestJson("GET", `/api/editor/pivots?path=${q(path)}`, isPivots);

export const refreshSnapshots = (path: string): Promise<{changed: boolean}> =>
    requestJson("POST", "/api/editor/snapshots", (v): v is {changed: boolean} => typeof v === "object" && v !== null && "changed" in v, {path});
