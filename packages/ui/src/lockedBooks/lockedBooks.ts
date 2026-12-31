// Books kept in a file with a password, the plain half: the wire shape of
// `/api/locked-books` (the shell crate's `locked_books/routes.rs`, the same in
// every app), its decoder, the requests, and the sentences the unlock page and
// Lock Books show. The runes store over it is `store.svelte.ts`.
//
// The password goes into one request body and nowhere else: no error, log or
// address made here can hold it.
//
// The words are "locked" and "protected file", never "image", "mount" or
// "volume".

import {authHeaders, withDeadline} from "#ui/api/client.js";

/** `none`: ordinary books, or no books. `open`: protected books are open. The rest are what the unlock page asks. */
export const STATES = ["none", "open", "locked", "chooseMain", "empty", "unsupported", "inUse", "away"] as const;
export type StateName = (typeof STATES)[number];

/** The `GET /api/locked-books` body. */
export interface Status {
    readonly state: StateName;
    /** What the user calls them: the file's name without its ending. */
    readonly name: string;
    /** Whether there is a password, and so something to lock. */
    readonly hasPassword: boolean;
    /** The journals to choose from, best guess first. */
    readonly candidates: readonly string[];
    /** Other books are open behind the question. */
    readonly canGoBack: boolean;
    /** File > Open can be shown from here. */
    readonly canOpenOther: boolean;
    /** The books were open a moment ago, and their folder went away. */
    readonly gone: boolean;
    /** The user has just locked them. */
    readonly justLocked: boolean;
    /** The cloud the file syncs with. */
    readonly cloud: string | null;
    /** The file is still on its way from there. */
    readonly downloading: boolean;
    /** The file asked for has been unlocked since, in Finder or by another app: it opens with no password. */
    readonly openElsewhere: boolean;
    /** Nothing can be saved in them. */
    readonly readOnly: boolean;
    /** How many bytes still fit, when that is few. */
    readonly left: number | null;
}

export const NO_LOCKED_BOOKS: Status = {
    state: "none",
    name: "",
    hasPassword: false,
    candidates: [],
    canGoBack: false,
    canOpenOther: false,
    gone: false,
    justLocked: false,
    cloud: null,
    downloading: false,
    openElsewhere: false,
    readOnly: false,
    left: null,
};

/** A program that keeps the books from being locked, and its files in them. */
export interface Holder {
    readonly program: string;
    readonly files: readonly string[];
}

/** How something the page asked for went. */
export type Outcome =
    | {readonly result: "ok" | "needsPassword" | "wrongPassword" | "chooseMain" | "empty" | "downloading" | "unsupported" | "inUse" | "missing"}
    | {readonly result: "busy"; readonly holders: readonly Holder[]}
    /** `detail` is what a program said about it, perhaps not in plain words. */
    | {readonly result: "failed"; readonly message: string; readonly detail: string | null};

export interface Answer {
    readonly outcome: Outcome;
    readonly status: Status;
}

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const texts = (value: unknown): string[] => (Array.isArray(value) ? value.filter((one): one is string => typeof one === "string") : []);

/** The status in `body`, or null when it is not one. */
export function decodeStatus(body: unknown): Status | null {
    if (!isObject(body)) return null;
    const {state} = body;
    if (typeof state !== "string" || !(STATES as readonly string[]).includes(state)) return null;
    return {
        state: state as StateName,
        name: typeof body.name === "string" ? body.name : "",
        hasPassword: body.hasPassword === true,
        candidates: texts(body.candidates),
        canGoBack: body.canGoBack === true,
        canOpenOther: body.canOpenOther === true,
        gone: body.gone === true,
        justLocked: body.justLocked === true,
        cloud: typeof body.cloud === "string" ? body.cloud : null,
        downloading: body.downloading === true,
        openElsewhere: body.openElsewhere === true,
        readOnly: body.readOnly === true,
        left: typeof body.left === "number" ? body.left : null,
    };
}

const PLAIN_RESULTS = ["ok", "needsPassword", "wrongPassword", "chooseMain", "empty", "downloading", "unsupported", "inUse", "missing"] as const;

function decodeOutcome(body: Record<string, unknown>): Outcome | null {
    const plain = PLAIN_RESULTS.find((result) => result === body.result);
    if (plain !== undefined) return {result: plain};
    if (body.result === "busy") {
        const holders = Array.isArray(body.holders) ? body.holders.filter(isObject) : [];
        return {result: "busy", holders: holders.map((one) => ({program: typeof one.program === "string" ? one.program : "", files: texts(one.files)}))};
    }
    if (body.result === "failed") {
        const {message, detail} = body;
        return {result: "failed", message: typeof message === "string" ? message : "That didn't work.", detail: typeof detail === "string" ? detail : null};
    }
    return null;
}

/** The answer to a `POST`, or null when it is not one. */
export function decodeAnswer(body: unknown): Answer | null {
    if (!isObject(body)) return null;
    const status = decodeStatus(body.status);
    const outcome = decodeOutcome(body);
    return status === null || outcome === null ? null : {outcome, status};
}

/** The requests, against the engine at `base` ("" = this page's origin). */
export interface LockedBooksApi {
    /** `none` from an engine without the routes. */
    status(): Promise<Status>;
    /** `null`: try again without one (it isn't needed, or was given already). */
    unlock(password: string | null): Promise<Answer>;
    /** The main journal, by its place in `candidates`. */
    choose(choice: number): Promise<Answer>;
    lock(): Promise<Answer>;
    /** Back to the books behind the question. */
    cancel(): Promise<Answer>;
    /** Show File > Open. */
    openOther(): Promise<void>;
    /** Show the unlocked folder in Finder. */
    showFolder(): Promise<void>;
}

/** Unlocking a big file on a slow drive takes a while; so does a first read of the books in it. */
const TIMEOUT_MS = 5 * 60_000;

async function send(fetcher: typeof fetch, base: string, method: "GET" | "POST", route: string, body?: unknown): Promise<Response> {
    const url = `${base}/api/locked-books${route}`;
    const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"}, url);
    return withDeadline(`${method} /api/locked-books${route}`, TIMEOUT_MS, undefined, async (signal) => {
        try {
            return await fetcher(url, {method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal, cache: "no-store"});
        } catch (cause) {
            throw new Error("Couldn't reach the app's own engine. Try again.", {cause});
        }
    });
}

export function lockedBooksApi(base: string, fetcher: typeof fetch = (input, init) => fetch(input, init)): LockedBooksApi {
    const post = async (route: string, body: unknown = {}): Promise<Answer> => {
        const response = await send(fetcher, base, "POST", route, body);
        const answer = response.ok ? decodeAnswer(await response.json().catch(() => null)) : null;
        if (answer === null) throw new Error(`The app couldn't do that (${response.status}). Try again.`);
        return answer;
    };
    const run = async (route: string, refused: string): Promise<void> => {
        const response = await send(fetcher, base, "POST", route, {});
        if (!response.ok) throw new Error(refused);
    };
    return {
        async status() {
            const response = await send(fetcher, base, "GET", "");
            if (!response.ok) return NO_LOCKED_BOOKS;
            return decodeStatus(await response.json().catch(() => null)) ?? NO_LOCKED_BOOKS;
        },
        unlock: (password) => post("/unlock", password === null ? {} : {password}),
        choose: (choice) => post("/main", {choice}),
        lock: () => post("/lock"),
        cancel: () => post("/cancel"),
        openOther: () => run("/other", "Choose File > Open in the app's own window."),
        showFolder: () => run("/show", "The folder couldn't be shown."),
    };
}

/** The page of the manual every "How to…" link opens. */
export const HELP_URL = "https://zmre.github.io/ledgeline/protecting-your-books/";

/** `a`, `a and b`, `a, b and c`; after three, how many more there are. */
function inWords(names: readonly string[]): string {
    const shown = names.length > 3 ? [...names.slice(0, 2), `${names.length - 2} more`] : names;
    return shown.length < 2 ? (shown[0] ?? "") : `${shown.slice(0, -1).join(", ")} and ${shown[shown.length - 1]}`;
}

/** What keeps the books from being locked, a sentence for each program. */
export function whyBusy(holders: readonly Holder[]): readonly string[] {
    const named = holders.filter(({program}) => program !== "");
    if (named.length === 0) return ["Another program still has a file in these books open."];
    return named.map(({program, files}) => `${program} still has ${files.length === 0 ? "these books" : inWords(files)} open.`);
}

/** What to do about [`whyBusy`]. */
export function whatToClose(holders: readonly Holder[]): string {
    const files = holders.reduce((count, holder) => count + holder.files.length, 0);
    return holders.length > 1 || files > 1 ? "Close them and try again." : "Close it and try again.";
}

const MEGABYTE = 1_000_000;

/** `bytes`, as Finder counts them. */
export function room(bytes: number): string {
    return bytes < MEGABYTE ? "less than 1 MB" : `${Math.floor(bytes / MEGABYTE)} MB`;
}
