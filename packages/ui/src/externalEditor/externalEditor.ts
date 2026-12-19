// The external editor: open a book's file, at a line, in the editor the user
// named in Settings. The engine does the launching; this is the wire contract
// every app shares.
//
// - `GET  /api/external-editor`      — the status below.
// - `POST /api/external-editor/open` — open one target; the body is the app's
//   own (Ledgeline names a transaction, a budget file's line or a scenario;
//   Reporter a report and an optional block; the invoicer a file of the books
//   and a line). The engine resolves the file inside the open books itself:
//   no client ever names a file outside them, or a program to run.
//
// The two settings are `externalEditor` (on/off) and `externalEditorCommand`
// (`neovide {filename} +{linenum}`; empty means `$VISUAL`). Both are kept in
// the global `ui-prefs.toml` only: a books folder's `ledgeline.toml` can't set
// them, since it travels with the books.

import {authHeaders, REQUEST_TIMEOUT_MS, withDeadline} from "#ui/api/client.js";

/** The two preference keys. */
export const EXTERNAL_EDITOR_KEY = "externalEditor";
export const EXTERNAL_EDITOR_COMMAND_KEY = "externalEditorCommand";

/** The placeholders a command may use. */
export const FILE_PLACEHOLDER = "{filename}";
export const LINE_PLACEHOLDER = "{linenum}";

/** The `GET /api/external-editor` body. */
export interface ExternalEditorStatus {
    /** This copy of the app can launch programs at all (not iOS, not prefs kept in the browser). Settings hides the section when false. */
    readonly supported: boolean;
    /** The `externalEditor` setting is on. */
    readonly enabled: boolean;
    /** Enabled, supported and the program was found: `E` opens the editor. */
    readonly available: boolean;
    /** The program that would run (an absolute path), when one was found. */
    readonly program: string | null;
    /** Why it isn't available although enabled, as a sentence. */
    readonly problem: string | null;
}

/** An engine without the route, or one that answers nothing usable. */
export const UNSUPPORTED: ExternalEditorStatus = {supported: false, enabled: false, available: false, program: null, problem: null};

/** What an open did: the file (relative to the books, for a message) and the line. */
export interface OpenedInEditor {
    readonly file: string;
    readonly line: number;
}

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null);

/** The status in `body`, or null when it is not one. */
export function decodeStatus(body: unknown): ExternalEditorStatus | null {
    if (!isObject(body) || typeof body.supported !== "boolean") return null;
    const supported = body.supported;
    const enabled = supported && body.enabled === true;
    return {
        supported,
        enabled,
        available: enabled && body.available === true,
        program: text(body.program),
        problem: text(body.problem),
    };
}

/** The open's answer in `body`, or null when it is not one. */
export function decodeOpened(body: unknown): OpenedInEditor | null {
    if (!isObject(body) || typeof body.file !== "string" || typeof body.line !== "number") return null;
    return {file: body.file, line: body.line};
}

/** A request refused or failed; `status` is the HTTP status (0 when none came back). */
export class ExternalEditorError extends Error {
    readonly status: number;
    constructor(status: number, message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "ExternalEditorError";
        this.status = status;
    }
}

/** The two requests, against the engine at `base` ("" = this page's origin). */
export interface ExternalEditorApi {
    status(): Promise<ExternalEditorStatus>;
    open(target: Readonly<Record<string, unknown>>): Promise<OpenedInEditor>;
}

async function call(fetcher: typeof fetch, base: string, method: "GET" | "POST", path: string, body?: unknown): Promise<unknown> {
    const url = `${base}${path}`;
    const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"}, url);
    return withDeadline(`${method} ${path}`, REQUEST_TIMEOUT_MS, undefined, async (signal) => {
        let response: Response;
        try {
            response = await fetcher(url, {method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal});
        } catch (cause) {
            throw new ExternalEditorError(0, "Couldn't reach the engine.", {cause});
        }
        let parsed: unknown = null;
        try {
            parsed = await response.json();
        } catch {
            // Not JSON: an engine without the route, or a proxy's error page.
        }
        if (!response.ok) {
            const reason = isObject(parsed) ? text(parsed.error) : null;
            throw new ExternalEditorError(response.status, reason ?? `The editor didn't open (HTTP ${response.status}).`);
        }
        return parsed;
    });
}

export function externalEditorApi(base: string, fetcher: typeof fetch = (input, init) => fetch(input, init)): ExternalEditorApi {
    return {
        async status() {
            const status = decodeStatus(await call(fetcher, base, "GET", "/api/external-editor"));
            if (status === null) throw new ExternalEditorError(200, "The engine's answer wasn't an editor status.");
            return status;
        },
        async open(target) {
            const opened = decodeOpened(await call(fetcher, base, "POST", "/api/external-editor/open", target));
            if (opened === null) throw new ExternalEditorError(200, "The engine's answer didn't say what it opened.");
            return opened;
        },
    };
}
