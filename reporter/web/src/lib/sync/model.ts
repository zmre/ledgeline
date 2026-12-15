// Sync in Reporter, as data: the wire shapes of `GET /api/sync/status` and
// `POST /api/sync/now`, their checks, and the sentences the top bar and the
// toast say. Pure: the clock comes in as an argument (epoch seconds).
//
// Reporter only runs Ledgeline's sync; anything that needs a person (a
// fetcher not allowed here, a refused login, held rows, a spreadsheet) is
// counted and sent to Ledgeline, never acted on here.

/** `GET /api/sync/status`. */
export interface SyncStatus {
    /** The open folder has books with `[sync]`: the Sync now button shows. */
    available: boolean;
    autoSync: boolean;
    running: boolean;
    /** The newest successful run on any device, epoch seconds. */
    lastRun: number | null;
    syncingElsewhere: boolean;
    /** Ledgeline has these books open on this device. */
    ledgelineInCharge: boolean;
    /** What the last run left for a person, in Ledgeline. */
    needsPerson: number;
}

export const NO_SYNC: SyncStatus = {
    available: false,
    autoSync: false,
    running: false,
    lastRun: null,
    syncingElsewhere: false,
    ledgelineInCharge: false,
    needsPerson: 0,
};

/** A unit skipped because another device was running it (Ledgeline's shape). */
export interface UnitElsewhere {
    kind: string;
    id: string;
    app: string;
    since: number;
}

/** `POST /api/sync/now`. */
export interface SyncRun {
    ok: boolean;
    imported: number;
    needsPerson: string[];
    syncingElsewhere: UnitElsewhere[];
    problems: string[];
}

const isObject = (body: unknown): body is Record<string, unknown> => typeof body === "object" && body !== null && !Array.isArray(body);
const isStrings = (value: unknown): value is string[] => Array.isArray(value) && value.every((v) => typeof v === "string");

export function isSyncStatus(body: unknown): body is SyncStatus {
    return (
        isObject(body) &&
        typeof body.available === "boolean" &&
        typeof body.autoSync === "boolean" &&
        typeof body.running === "boolean" &&
        (body.lastRun === null || typeof body.lastRun === "number") &&
        typeof body.syncingElsewhere === "boolean" &&
        typeof body.ledgelineInCharge === "boolean" &&
        typeof body.needsPerson === "number"
    );
}

export function isSyncRun(body: unknown): body is SyncRun {
    return (
        isObject(body) &&
        typeof body.ok === "boolean" &&
        typeof body.imported === "number" &&
        isStrings(body.needsPerson) &&
        Array.isArray(body.syncingElsewhere) &&
        body.syncingElsewhere.every((u) => isObject(u) && typeof u.id === "string") &&
        isStrings(body.problems)
    );
}

/** `"just now"`, `"5 min ago"`, `"2 h ago"`, `"3 days ago"`. */
export function ago(seconds: number): string {
    const s = Math.max(0, seconds);
    if (s < 60) return "just now";
    if (s < 3600) return `${Math.floor(s / 60)} min ago`;
    if (s < 86_400) return `${Math.floor(s / 3600)} h ago`;
    const days = Math.floor(s / 86_400);
    return days === 1 ? "1 day ago" : `${days} days ago`;
}

/**
 * The top bar's compact status: `"Syncing…"`, `"Syncing on another device"`,
 * `"Synced 2 h ago"`, `"Not synced yet"`; null when the books have no sync.
 */
export function statusText(status: SyncStatus, now: number, busy = false): string | null {
    if (!status.available) return null;
    if (busy || status.running) return "Syncing…";
    if (status.syncingElsewhere) return "Syncing on another device";
    if (status.lastRun === null) return "Not synced yet";
    return `Synced ${ago(now - status.lastRun)}`;
}

/** `"2 need attention — open Ledgeline"`, or null when none do. */
export function attention(count: number): string | null {
    if (count <= 0) return null;
    return `${count} ${count === 1 ? "needs" : "need"} attention — open Ledgeline`;
}

/** What the toast after Sync now says. */
export interface RunToast {
    text: string;
    kind: "info" | "error";
}

/** `"Imported 5 · 2 need attention — open Ledgeline"`, or what failed. */
export function runToast(run: SyncRun): RunToast {
    const parts: string[] = [];
    if (run.imported > 0) parts.push(`Imported ${run.imported}`);
    else if (run.syncingElsewhere.length > 0) parts.push("Syncing on another device");
    else parts.push("Nothing new");
    const needs = attention(run.needsPerson.length);
    if (needs !== null) parts.push(needs);
    if (run.problems.length > 0) {
        const more = run.problems.length > 1 ? ` (and ${run.problems.length - 1} more)` : "";
        parts.push(`Sync failed: ${run.problems[0]}${more}`);
    }
    return {text: parts.join(" · "), kind: run.ok && run.problems.length === 0 ? "info" : "error"};
}
