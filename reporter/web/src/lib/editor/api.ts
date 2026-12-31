// The block editor's client (`/api/editor/*`).
import {requestJson} from "../api.js";
import {
    isBooks,
    isEntries,
    isFolders,
    isJournalChoices,
    isMoved,
    isBuilt,
    isCreated,
    isInspected,
    isNewOptions,
    isPivots,
    isReadyBlocks,
    isReportSource,
    isSaved,
    isSchema,
    isThumbnails,
    isTrackerBlocks,
    type Books,
    type Entries,
    type JournalChoices,
    type Moved,
    type Built,
    type Inspected,
    type NewOptions,
    type Pivots,
    type ReadyBlocks,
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
    /** Root-relative journals, written relative to the report. */
    journals?: string[];
    /** The file name (from the title, editable). */
    name?: string;
}): Promise<{path: string}> => requestJson("POST", "/api/editor/new", isCreated, body);

export const duplicateReport = (path: string): Promise<{path: string}> => requestJson("POST", "/api/editor/duplicate", isCreated, {path});

export const fetchTrackerBlocks = (path: string | null): Promise<TrackerBlock[]> =>
    requestJson("GET", path === null ? "/api/editor/trackers" : `/api/editor/trackers?path=${q(path)}`, isTrackerBlocks);

export const fetchReadyBlocks = (path: string | null): Promise<ReadyBlocks> =>
    requestJson("GET", path === null ? "/api/editor/ready" : `/api/editor/ready?path=${q(path)}`, isReadyBlocks);

export const fetchPivots = (path: string): Promise<Pivots> => requestJson("GET", `/api/editor/pivots?path=${q(path)}`, isPivots);

export const refreshSnapshots = (path: string): Promise<{changed: boolean}> =>
    requestJson("POST", "/api/editor/snapshots", (v): v is {changed: boolean} => typeof v === "object" && v !== null && "changed" in v, {path});

// ---- authoring ----

export const fetchJournals = (path: string | null): Promise<JournalChoices> =>
    requestJson("GET", path === null ? "/api/editor/journals" : `/api/editor/journals?path=${q(path)}`, isJournalChoices);

/** Set the report's journals (root-relative; written relative to the report). */
export const setJournals = (path: string, journals: string[], revision: string): Promise<Saved> =>
    requestJson("PUT", "/api/editor/journals", isSaved, {path, journals, revision});

/** Delete an args file a write reported unused (the server checks again that nothing names it). */
export const deleteArgs = (path: string): Promise<{removed: string}> =>
    requestJson(
        "POST",
        "/api/editor/args/delete",
        (v: unknown) => typeof v === "object" && v !== null && typeof (v as {removed?: unknown}).removed === "string",
        {path}
    );

export const makeRelative = (path: string, revision: string): Promise<Saved> => requestJson("POST", "/api/editor/journals/relative", isSaved, {path, revision});

export const renameReport = (path: string, to: string, revision: string): Promise<Moved> =>
    requestJson("POST", "/api/editor/rename", isMoved, {path, to, revision});

export const fetchFolders = (): Promise<string[]> => requestJson<{folders: string[]}>("GET", "/api/editor/folders", isFolders).then((f) => f.folders);

export const fetchBooks = (path: string | null): Promise<Books> =>
    requestJson("GET", path === null ? "/api/editor/books" : `/api/editor/books?path=${q(path)}`, isBooks);

export const fetchEntries = (path: string, id: string): Promise<Entries> => requestJson("POST", "/api/blocks/entries", isEntries, {path, id});
