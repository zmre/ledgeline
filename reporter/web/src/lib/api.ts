// Reporter's API client. The SPA is served by
// `ledgeline-reporter` under /app, so every request is same-origin and
// relative. The token comes from packages/ui's client (injected by the
// window, or adopted from the `#token=` launch fragment).
import {ApiShapeError, ApiUnreachableError, ConflictError, authHeaders, REQUEST_TIMEOUT_MS, withDeadline} from "#ui/api/client.js";
import {isFolder, isRenderAll, isReportDetail, isBlockResult, type BlockResult, type Folder, type RenderAll, type ReportDetail, type View} from "./types.js";

/** Thrown for a 503: the feature needs the desktop app (PDF, Open folder…). */
export class UnavailableError extends Error {
    constructor(message: string) {
        super(message);
        this.name = "UnavailableError";
    }
}

/** The server's own sentence for a failed request (`{"error": "…"}`), else the status line. */
export async function failureMessage(method: string, path: string, response: Response): Promise<string> {
    try {
        const body: unknown = await response.json();
        if (typeof body === "object" && body !== null && "error" in body && typeof body.error === "string" && body.error !== "") return body.error;
    } catch {
        // Not JSON.
    }
    return `${method} ${path}: HTTP ${response.status}`;
}

/** Requests that touch neither the folder nor its books: quick, or something is wrong. */
const QUICK = new Set(["/api/version", "/api/session", "/api/samples", "/api/editor/schema", "/api/editor/source"]);

/**
 * Requests with no limit, because no length of time says they failed: they
 * wait for the user (the folder and save dialogs), for a bank (a sync), or
 * for as many hledger runs as the report has blocks or the books have trackers.
 */
const UNLIMITED = new Set([
    "/api/open",
    "/api/export/pdf",
    "/api/sync/now",
    "/api/blocks/render-all",
    "/api/editor/snapshots",
    "/api/editor/thumbnails",
    "/api/track",
    "/api/track/detail",
]);

/** Everything else reads or writes the books: far longer than the first read of a very big journal takes. */
const BOOKS_TIMEOUT_MS = 10 * 60_000;

/** How long a request to `path` may take, headers and body, before the app gives up on it; null: as long as it takes. */
export function requestLimit(path: string): number | null {
    const route = path.split("?")[0] ?? path;
    if (UNLIMITED.has(route)) return null;
    return QUICK.has(route) ? REQUEST_TIMEOUT_MS : BOOKS_TIMEOUT_MS;
}

/** Run one request to `path` under its {@link requestLimit}. */
export function limited<T>(method: string, path: string, run: (signal?: AbortSignal) => Promise<T>): Promise<T> {
    const limit = requestLimit(path);
    return limit === null ? run() : withDeadline(`${method} ${path}`, limit, undefined, run);
}

async function send(method: string, path: string, body: unknown, signal?: AbortSignal): Promise<Response> {
    const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"}, path);
    let response: Response;
    try {
        response = await fetch(path, {method, headers, body: body === undefined ? undefined : JSON.stringify(body), cache: "no-store", signal});
    } catch (error) {
        throw new ApiUnreachableError(`${method} ${path}: ${String(error)}`, {cause: error});
    }
    if (response.status === 503) throw new UnavailableError(await failureMessage(method, path, response));
    // A stale revision (the file changed since it was read): the editors re-read and rebase, or say so.
    if (response.status === 409) throw new ConflictError(await failureMessage(method, path, response));
    if (!response.ok) throw new ApiUnreachableError(await failureMessage(method, path, response));
    return response;
}

const call = (method: string, path: string, body?: unknown): Promise<Response> => limited(method, path, (signal) => send(method, path, body, signal));

async function json<T>(method: string, path: string, check: (body: unknown) => boolean, body?: unknown): Promise<T> {
    const parsed: unknown = await limited(method, path, async (signal) => (await send(method, path, body, signal)).json());
    if (!check(parsed)) throw new ApiShapeError(`${method} ${path}: not the shape this app expects`);
    return parsed as T;
}

// The block editor's client (editor/api.ts) uses the same request path.
export const requestJson = json;

const isObject = (body: unknown): body is Record<string, unknown> => typeof body === "object" && body !== null && !Array.isArray(body);

let session: Promise<void> | null = null;

/** The session cookie MBR's pages and search need. Asked for once; a failure is forgotten. */
export function ensureSession(): Promise<void> {
    session ??= call("POST", "/api/session").then(
        () => undefined,
        (error: unknown) => {
            session = null;
            throw error;
        }
    );
    return session;
}

export function resetSession(): void {
    session = null;
}

/** What this server can do (`GET /api/version`): `--server` has no dialogs or companion app. */
export interface Capabilities {
    pdf: boolean;
    dialogs: boolean;
    /** Exports go to the system share sheet (the iOS app). */
    share: boolean;
    openLedgeline: boolean;
}

export const NO_CAPABILITIES: Capabilities = {pdf: false, dialogs: false, share: false, openLedgeline: false};

export async function fetchCapabilities(): Promise<Capabilities> {
    const body = await json<Record<string, unknown>>("GET", "/api/version", (b) => isObject(b));
    const caps = isObject(body.capabilities) ? body.capabilities : {};
    return {pdf: caps.pdf === true, dialogs: caps.dialogs === true, share: caps.share === true, openLedgeline: caps.openLedgeline === true};
}

export const fetchFolder = (): Promise<Folder> => json<Folder>("GET", "/api/folder", isFolder);

/** `GET /api/folder/last-report`: the report viewed last in the open folder on this machine, or null. */
export async function fetchLastReport(): Promise<string | null> {
    const body = await json<{path: unknown}>("GET", "/api/folder/last-report", (b) => isObject(b) && (b.path === null || typeof b.path === "string"));
    return typeof body.path === "string" ? body.path : null;
}

/** `PUT /api/folder/last-report`: `path` is the report to reopen next time (the app's own state, not the folder's). */
export async function setLastReport(path: string): Promise<void> {
    await call("PUT", "/api/folder/last-report", {path});
}

export const fetchReport = (path: string): Promise<ReportDetail> => json<ReportDetail>("GET", `/api/report?path=${encodeURIComponent(path)}`, isReportDetail);

export async function setView(path: string, view: View | null): Promise<void> {
    await call("PUT", "/api/view", {path, view});
}

export const renderAll = (path: string, width?: number): Promise<RenderAll> => json<RenderAll>("POST", "/api/blocks/render-all", isRenderAll, {path, width});

export const renderBlock = (path: string, id: string, width?: number): Promise<BlockResult> =>
    json<BlockResult>("POST", "/api/blocks/render", isBlockResult, {path, id, width});

/** `POST /api/open`: the folder picker (no path), or a path. Null when cancelled; "unlock" when the unlock page has something to ask first. */
export async function openFolder(path?: string): Promise<Folder | "unlock" | null> {
    const body = await json<unknown>("POST", "/api/open", (b) => isObject(b), path === undefined ? {} : {path});
    if (isObject(body) && body.cancelled === true) return null;
    if (isObject(body) && body.unlock === true) return "unlock";
    if (!isFolder(body)) throw new ApiShapeError("POST /api/open: not the shape this app expects");
    return body;
}

/** A sample folder "Open sample…" can write and open. */
export interface SampleFolder {
    id: string;
    title: string;
    description: string;
    /** The report it opens on, relative to the folder. */
    opens: string;
}

export const isSampleFolder = (s: unknown): s is SampleFolder =>
    isObject(s) && typeof s.id === "string" && typeof s.title === "string" && typeof s.description === "string" && typeof s.opens === "string";

/** `GET /api/samples`: the sample folders. */
export async function fetchSamples(): Promise<SampleFolder[]> {
    const body = await json<{samples: SampleFolder[]}>(
        "GET",
        "/api/samples",
        (b) => isObject(b) && Array.isArray(b.samples) && b.samples.every(isSampleFolder)
    );
    return body.samples;
}

/** `POST /api/samples/open`: writes the sample as of today and opens it (the answer is `/api/open`'s). */
export async function openSample(id: string): Promise<Folder> {
    const body = await json<unknown>("POST", "/api/samples/open", (b) => isObject(b), {id});
    if (!isFolder(body)) throw new ApiShapeError("POST /api/samples/open: not the shape this app expects");
    return body;
}

/** Where an export went: a file, nowhere, or the share sheet (now showing). */
export type ExportOutcome = {saved: string} | {cancelled: true} | {shared: true};

const isExportOutcome = (b: unknown): b is ExportOutcome => isObject(b) && (typeof b.saved === "string" || b.cancelled === true || b.shared === true);

export async function exportPdf(path: string, to?: string): Promise<ExportOutcome> {
    return json<ExportOutcome>("POST", "/api/export/pdf", isExportOutcome, {path, to});
}

/**
 * A workbook's bytes saved through the
 * desktop's dialog, which starts where PDF's does. `UnavailableError`
 * without the desktop (the caller downloads it instead).
 */
export async function saveWorkbook(name: string, bytes: ArrayBuffer): Promise<ExportOutcome> {
    const path = `/api/export/xlsx?name=${encodeURIComponent(name)}`;
    const headers = authHeaders({Accept: "application/json", "Content-Type": "application/octet-stream"}, path);
    let response: Response;
    try {
        // No limit: it waits on the save dialog.
        response = await fetch(path, {method: "POST", headers, body: bytes, cache: "no-store"});
    } catch (error) {
        throw new ApiUnreachableError(`POST ${path}: ${String(error)}`, {cause: error});
    }
    if (response.status === 503) throw new UnavailableError(await failureMessage("POST", path, response));
    if (!response.ok) throw new ApiUnreachableError(await failureMessage("POST", path, response));
    const body: unknown = await response.json();
    if (!isExportOutcome(body)) throw new ApiShapeError(`POST ${path}: not the shape this app expects`);
    return body;
}

export async function openInLedgeline(path?: string): Promise<void> {
    await call("POST", "/api/companion/ledgeline", path === undefined ? {} : {path});
}

export interface SearchHit {
    url_path: string;
    title: string | null;
    snippet: string | null;
    score: number;
}

/** MBR's search (`POST /.mbr/search`), behind the session cookie. */
export async function mbrSearch(body: {
    q: string;
    limit: number;
    folder?: string;
    folder_scope?: "current" | "everywhere";
    today: string;
}): Promise<SearchHit[]> {
    await ensureSession();
    const response = await fetch("/.mbr/search", {
        method: "POST",
        headers: {"Content-Type": "application/json", Accept: "application/json"},
        body: JSON.stringify({scope: "all", filetype: "markdown", ...body}),
        credentials: "same-origin",
    });
    if (!response.ok) throw new ApiUnreachableError(await failureMessage("POST", "/.mbr/search", response));
    const parsed: unknown = await response.json();
    if (!isObject(parsed) || !Array.isArray(parsed.results)) throw new ApiShapeError("POST /.mbr/search: not the shape this app expects");
    return parsed.results.filter((r): r is SearchHit => isObject(r) && typeof r.url_path === "string");
}
