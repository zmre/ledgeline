// Uncaught client errors: what the user sees, and what the server's log gets.
//
// The desktop app's webview has no inspector in a release build, so an
// exception in the UI used to end as SvelteKit's bare "500 Internal Error"
// with the real message in a console nobody could open. Every app now:
//
//  - keeps the real message for the error page (`createHandleError`, used as
//    the client `handleError` hook),
//  - posts each uncaught error to the engine's `POST /api/client-log`
//    (`reportClientError`), which writes it to the server's stderr, so a
//    launch from a terminal shows it,
//  - listens for `error` and `unhandledrejection` on the window
//    (`installGlobalErrorReporting`).
//
// Reporting never throws and never retries: it is best effort, on a channel
// that may itself be what is broken.

import {authHeaders} from "#ui/api/client.js";

/** Where a report came from. */
export type ErrorSource = "handleError" | "error" | "unhandledrejection" | "boundary";

/** One report, as `POST /api/client-log` takes it. */
export interface ClientErrorReport {
    source: ErrorSource;
    message: string;
    route: string;
    stack?: string;
}

/** The server refuses a body over 8 KiB; the stack is cut to fit well inside it. */
const MAX_STACK_CHARS = 6000;
const MAX_MESSAGE_CHARS = 1000;
/** The same error reported twice within this many ms is sent once. */
const DEDUPE_MS = 2000;

/** The message and stack of anything thrown, never throwing itself. */
export function errorDetails(error: unknown): {message: string; stack?: string} {
    try {
        if (error instanceof Error) {
            const message = error.message.trim() !== "" ? error.message : error.name || "Unknown error";
            return {message, stack: typeof error.stack === "string" ? error.stack : undefined};
        }
        if (typeof error === "string") return {message: error || "Unknown error"};
        if (error !== null && typeof error === "object" && "message" in error) {
            const message = (error as {message: unknown}).message;
            if (typeof message === "string" && message !== "") return {message};
        }
        const text = String(error);
        return {message: text === "" ? "Unknown error" : text};
    } catch {
        return {message: "Unknown error"};
    }
}

/** The report for `error`, capped to what the server accepts. */
export function buildReport(source: ErrorSource, error: unknown, route: string): ClientErrorReport {
    const {message, stack} = errorDetails(error);
    const report: ClientErrorReport = {source, message: message.slice(0, MAX_MESSAGE_CHARS), route: route.slice(0, 200)};
    if (stack !== undefined) report.stack = stack.slice(0, MAX_STACK_CHARS);
    return report;
}

/**
 * Plain-text details for the "Copy details" buttons: enough for a bug report,
 * nothing from the journal beyond what the message itself says.
 */
export function detailsText(input: {status?: number; message: string; route: string; stack?: string; app?: string}): string {
    const lines = [
        input.app === undefined ? null : `App: ${input.app}`,
        input.status === undefined ? null : `Status: ${input.status}`,
        `Message: ${input.message}`,
        `Page: ${input.route}`,
        typeof navigator === "undefined" ? null : `Browser: ${navigator.userAgent}`,
        `Time: ${new Date().toISOString()}`,
        input.stack === undefined || input.stack === "" ? null : `Stack:\n${input.stack}`,
    ];
    return lines.filter((line) => line !== null).join("\n");
}

/** Where the engine is: a base URL to prefix `/api/client-log` with ("" for same-origin). */
type BaseResolver = () => string | null;

let resolveBase: BaseResolver = () => "";
let lastKey = "";
let lastAt = 0;

/**
 * Point reporting at the app's engine. Ledgeline passes its configured server
 * URL (the SPA may be served by vite in development); the invoicer and
 * Reporter are same-origin and need not call this. A resolver answering
 * `null` turns reporting off (no engine configured yet).
 */
export function configureErrorReporting(base: BaseResolver): void {
    resolveBase = base;
}

/** The current page's path (no query: a query can name accounts). */
export function currentRoute(): string {
    return typeof window === "undefined" ? "" : window.location.pathname;
}

/** Send `report` to the engine's log. Best effort; never throws. */
export function reportClientError(report: ClientErrorReport): void {
    try {
        const now = Date.now();
        const key = `${report.source}|${report.message}`;
        if (key === lastKey && now - lastAt < DEDUPE_MS) return;
        lastKey = key;
        lastAt = now;
        if (typeof fetch !== "function") return;
        const base = resolveBase();
        if (base === null) return;
        const url = `${base.replace(/\/+$/, "")}/api/client-log`;
        void fetch(url, {
            method: "POST",
            headers: authHeaders({"Content-Type": "application/json"}, url),
            body: JSON.stringify(report),
            keepalive: true,
        }).catch(() => {
            // The log is unreachable too: the console already has it.
        });
    } catch {
        // Reporting must never become the error.
    }
}

/**
 * What SvelteKit hands its client `handleError` hook, structurally (this
 * package does not depend on SvelteKit): `kind` is `"unknown"` for anything
 * the app's own code threw.
 */
export interface CaughtClientError {
    kind: string;
    error: unknown;
    event?: {url?: URL};
}

/**
 * The client `handleError` hook: logs to the console as SvelteKit's default
 * does, reports to the engine, and keeps the real message for the error page
 * instead of "Internal Error". Framework errors (a 404) keep their own.
 */
export function createHandleError(): (input: CaughtClientError) => {message: string} | undefined {
    return ({kind, error, event}) => {
        if (kind !== "unknown") return undefined;
        console.error(error);
        const route = event?.url?.pathname ?? currentRoute();
        reportClientError(buildReport("handleError", error, route));
        return {message: errorDetails(error).message};
    };
}

let installed = false;

/**
 * Report the window's uncaught errors and unhandled rejections. Idempotent;
 * returns a function that removes the listeners (for tests).
 */
export function installGlobalErrorReporting(): () => void {
    if (typeof window === "undefined" || installed) return () => {};
    installed = true;
    const onError = (event: ErrorEvent) => {
        reportClientError(buildReport("error", event.error ?? event.message, currentRoute()));
    };
    const onRejection = (event: PromiseRejectionEvent) => {
        reportClientError(buildReport("unhandledrejection", event.reason, currentRoute()));
    };
    window.addEventListener("error", onError);
    window.addEventListener("unhandledrejection", onRejection);
    return () => {
        window.removeEventListener("error", onError);
        window.removeEventListener("unhandledrejection", onRejection);
        installed = false;
    };
}

/** Forget the de-duplication memory (tests). */
export function resetReportingForTests(): void {
    lastKey = "";
    lastAt = 0;
    resolveBase = () => "";
}
