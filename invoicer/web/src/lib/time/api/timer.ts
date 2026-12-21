// Ledgeline Timer's two calls: `GET /api/timer` (can the menu bar timer be
// opened here? Only in the macOS desktop app) and `POST /api/timer/open`
// (open it, handing it these books if it has none yet). Same-origin and
// token-gated like lib/api.ts. A refusal is an EditorApiError carrying the
// server's `code` (`timer-unavailable`) and its sentence.
//
// `TimerApi` is the seam the menu bar store takes, so its tests pass their own.
import {send} from "#lib/editorApi.js";

const isObject = (body: unknown): body is Record<string, unknown> => typeof body === "object" && body !== null && !Array.isArray(body);

/** `GET /api/timer`. */
export interface TimerStatus {
    available: boolean;
}

/** `POST /api/timer/open`: the Timer's books after it (an absolute main journal), or none. */
export interface TimerOpened {
    books: string | null;
}

/** The requests the menu bar store makes. */
export interface TimerApi {
    status: () => Promise<TimerStatus>;
    open: () => Promise<TimerOpened>;
}

/** The server's API. */
export const httpTimerApi: TimerApi = {
    status: () => send<TimerStatus>("GET", "/api/timer", (b) => isObject(b) && typeof b.available === "boolean"),
    open: () => send<TimerOpened>("POST", "/api/timer/open", (b) => isObject(b) && (b.books === null || typeof b.books === "string"), {}),
};
