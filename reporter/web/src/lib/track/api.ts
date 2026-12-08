// Track's client (`/api/track*`, plan 57 §6) and the accounts editor's
// host routes (`/api/accounts*` with `?journal=`). Same-origin, the app's
// token, the server's own sentence on a failure.

import {ApiShapeError, ApiUnreachableError, authHeaders} from "#ui/api/client.js";
import {failureMessage} from "#lib/api.js";
import {
    isDetail,
    isLogged,
    isQuickAnswer,
    isSlots,
    isTrackList,
    type Detail,
    type Favourite,
    type GoalPeriodWord,
    type Interval,
    type Logged,
    type NewTrackerResult,
    type QuickAnswer,
    type Slot,
    type TrackerKind,
    type TrackList,
} from "./types.js";

/** A refused request: the server's sentence, and whether it was a conflict (409). */
export class TrackRequestError extends Error {
    constructor(
        message: string,
        readonly status: number
    ) {
        super(message);
        this.name = "TrackRequestError";
    }

    get conflict(): boolean {
        return this.status === 409;
    }
}

export async function request<T>(method: string, path: string, body?: unknown, check: (v: unknown) => boolean = () => true): Promise<T> {
    const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"}, path);
    let response: Response;
    try {
        response = await fetch(path, {method, headers, body: body === undefined ? undefined : JSON.stringify(body), cache: "no-store"});
    } catch (error) {
        throw new ApiUnreachableError(`${method} ${path}: ${String(error)}`, {cause: error});
    }
    if (!response.ok) throw new TrackRequestError(await failureMessage(method, path, response), response.status);
    const parsed: unknown = await response.json();
    if (!check(parsed)) throw new ApiShapeError(`${method} ${path}: not the shape this app expects`);
    return parsed as T;
}

const query = (params: Record<string, string | number | undefined>): string => {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) if (value !== undefined && value !== "") search.set(key, String(value));
    const text = search.toString();
    return text === "" ? "" : `?${text}`;
};

export const fetchTrackers = (today: string): Promise<TrackList> => request("GET", `/api/track${query({today})}`, undefined, isTrackList);

export interface LogInput {
    journal: string;
    tracker: string;
    value?: string;
    date: string;
    tags: {name: string; value: string}[];
    note?: string;
    today: string;
}

export const logEntry = (input: LogInput): Promise<Logged> => request("POST", "/api/track/log", input, isLogged);

export const undoEntry = (undo: string): Promise<{file: string}> => request("POST", "/api/track/undo", {undo});

export interface QuickInput {
    line: string;
    today: string;
    log: boolean;
    /** The date chip's word (`yesterday`, `mon`, `12-03`); the line's own date wins. */
    date?: string;
    /** A picked favourite. */
    pick?: {account: string; from?: string; commodity?: string};
}

export const quickLog = (input: QuickInput): Promise<QuickAnswer> => request("POST", "/api/track/quick", input, isQuickAnswer);

export const fetchSlots = async (): Promise<Slot[]> => (await request<{slots: Slot[]}>("GET", "/api/track/favourites", undefined, isSlots)).slots;

export const savePinned = async (pinned: Favourite[]): Promise<Slot[]> =>
    (await request<{slots: Slot[]}>("PUT", "/api/track/favourites", {pinned}, isSlots)).slots;

export const setGoal = (
    journal: string,
    tracker: string,
    period: string,
    amount: string | null
): Promise<{file: string; changed: boolean; warning: string | null}> => request("PUT", "/api/track/goal", {journal, tracker, period, amount});

export const declareCommodity = (journal: string, unit: string, near?: string): Promise<{file: string; line: string; changed: boolean}> =>
    request("POST", "/api/track/commodity", {journal, unit, near});

export const saveAsTracker = (journal: string, account: string, kind: TrackerKind, unit?: string): Promise<{missingCommodity: string | null}> =>
    request("POST", "/api/track/save-as-tracker", {journal, account, kind, unit});

export interface NewTrackerInput {
    journal?: string;
    account: string;
    kind: TrackerKind;
    unit?: string;
    goal?: {period: GoalPeriodWord; amount: string};
}

export const newTracker = (input: NewTrackerInput): Promise<NewTrackerResult> => request("POST", "/api/track/new", input);

export const fetchDetail = (journal: string, tracker: string, interval: Interval, today: string, width?: number): Promise<Detail> =>
    request("GET", `/api/track/detail${query({journal, tracker, interval, today, width})}`, undefined, isDetail);

export const fetchFolders = async (): Promise<string[]> => (await request<{folders: string[]}>("GET", "/api/track/folders")).folders;

export const saveReport = (input: {journal: string; tracker: string; interval: Interval; folder: string; name?: string}): Promise<{path: string}> =>
    request("POST", "/api/track/save-report", input);
