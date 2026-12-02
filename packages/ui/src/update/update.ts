// The opt-in update checker's plain half (plan 53): the wire shape of
// `GET /api/update` and `POST /api/update/check`, its decoder, the two
// requests, and the pure rules for when a dialog shows and when to ask the
// engine again. Both SPAs (Ledgeline and the invoicer) share it; the runes
// store that drives the dialogs is `checker.svelte.ts`.
//
// The SPA never talks to GitHub and never builds the download URL: the engine
// makes the one request (only with the pref "on", or for an explicit Check
// now) and hands back the release page it validated (U2, U9).

import {authHeaders, REQUEST_TIMEOUT_MS, withDeadline} from "#ui/api/client.js";

/** `checkForUpdates` (U1): "ask" until the user answers the consent dialog. */
export const CHECK_PREFS = ["ask", "on", "off"] as const;
export type CheckPref = (typeof CHECK_PREFS)[number];
export const CHECK_PREF_DEFAULT: CheckPref = "ask";

export const isCheckPref = (value: unknown): value is CheckPref => (CHECK_PREFS as readonly unknown[]).includes(value);

/** What the engine knows this launch. `unavailable`: nix, `LEDGELINE_UPDATE_CHECK=off`, prefs kept in the browser. */
export const UPDATE_STATES = ["unavailable", "idle", "pending", "upToDate", "available", "failed"] as const;
export type UpdateState = (typeof UPDATE_STATES)[number];

/** The `GET /api/update` body. */
export interface UpdateStatus {
    readonly current: string;
    readonly state: UpdateState;
    /** The newest release, on `upToDate` and `available`. */
    readonly latest: string | null;
    /** The release page the engine validated, on `available`. Opened as given, never built here. */
    readonly url: string | null;
    /** `available`, but the user skipped this version (or a later one). */
    readonly skipped: boolean;
    /** Installed with `cargo install` (U10). */
    readonly cargo: boolean;
    /** Why the last check failed, on `failed`. */
    readonly error: string | null;
}

/** An engine that answers nothing usable is treated as one that cannot check. */
export const UNAVAILABLE: UpdateStatus = {current: "", state: "unavailable", latest: null, url: null, skipped: false, cargo: false, error: null};

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null);

/** Only an https link is ever opened, whatever the engine said. */
function httpsUrl(value: unknown): string | null {
    if (typeof value !== "string") return null;
    try {
        return new URL(value).protocol === "https:" ? value : null;
    } catch {
        return null;
    }
}

/** The status in `body`, or null when it is not one. */
export function decodeUpdateStatus(body: unknown): UpdateStatus | null {
    if (!isObject(body)) return null;
    const state = body.state;
    if (typeof state !== "string" || !(UPDATE_STATES as readonly string[]).includes(state)) return null;
    const status: UpdateStatus = {
        current: typeof body.current === "string" ? body.current : "",
        state: state as UpdateState,
        latest: text(body.latest),
        url: httpsUrl(body.url),
        skipped: body.skipped === true,
        cargo: body.cargo === true,
        error: text(body.error),
    };
    // "available" with nothing to show or open is not something to prompt about.
    if (status.state === "available" && (status.latest === null || status.url === null))
        return {...status, state: "failed", error: "The engine's answer named no release."};
    return status;
}

/** What gates both dialogs besides the engine's status. */
export interface PromptContext {
    readonly status: UpdateStatus | null;
    readonly pref: CheckPref;
    /** A ledger (Ledgeline) or books (the invoicer) is open, and not the New-ledger wizard (U11). */
    readonly ledgerOpen: boolean;
    /** Another modal is up: the dialogs wait for it to close (U8). */
    readonly otherModal: boolean;
    /** The available dialog was answered (Not now, Open) or a Check now already said it, this launch. */
    readonly dismissed: boolean;
}

/** The consent dialog (U1, U11): asked once, after a ledger opens, never over another modal. */
export function showConsent(c: PromptContext): boolean {
    return c.status !== null && c.status.state !== "unavailable" && c.pref === "ask" && c.ledgerOpen && !c.otherModal;
}

/** The "newer version" dialog (U8): not for a skipped version, not twice in a launch, never over another modal. */
export function showAvailable(c: PromptContext): boolean {
    return c.status !== null && c.status.state === "available" && !c.status.skipped && !c.dismissed && c.ledgerOpen && !c.otherModal;
}

/** How long to wait before asking again while the startup check is under way (U7), and how many times. */
export const POLL_DELAY_MS = 15_000;
export const MAX_POLLS = 2;

/**
 * Ask the engine again? Only while its startup check may still land: it is
 * running (`pending`), or the pref is on and it has not started (`idle`).
 */
export function shouldPoll(status: UpdateStatus | null, pref: CheckPref, polls: number, maxPolls = MAX_POLLS): boolean {
    if (status === null || polls >= maxPolls) return false;
    return status.state === "pending" || (status.state === "idle" && pref === "on");
}

/** The cargo line (U10), per app. */
export function cargoCommand(crate: string): string {
    return `cargo install ${crate} --locked`;
}

/** The request refused or failed; `status` is the HTTP status (0 when none came back). */
export class UpdateRequestError extends Error {
    readonly status: number;
    constructor(status: number, message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "UpdateRequestError";
        this.status = status;
    }
}

/** The two requests, against the engine at `base` ("" = this page's origin). */
export interface UpdateApi {
    status(): Promise<UpdateStatus>;
    check(manual: boolean): Promise<UpdateStatus>;
}

async function call(fetcher: typeof fetch, base: string, method: "GET" | "POST", path: string, body?: unknown): Promise<UpdateStatus> {
    const url = `${base}${path}`;
    const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"}, url);
    return withDeadline(`${method} ${path}`, REQUEST_TIMEOUT_MS, undefined, async (signal) => {
        let response: Response;
        try {
            response = await fetcher(url, {method, headers, body: body === undefined ? undefined : JSON.stringify(body), signal});
        } catch (cause) {
            throw new UpdateRequestError(0, "Couldn't reach Ledgeline's engine.", {cause});
        }
        let parsed: unknown = null;
        try {
            parsed = await response.json();
        } catch {
            // A body that isn't JSON: an engine without the route (hledger-web) or a proxy's error page.
        }
        if (!response.ok) {
            const reason = isObject(parsed) ? text(parsed.error) : null;
            throw new UpdateRequestError(response.status, reason ?? `The check was refused (HTTP ${response.status}).`);
        }
        const status = decodeUpdateStatus(parsed);
        if (status === null) throw new UpdateRequestError(response.status, "The engine's answer wasn't an update status.");
        return status;
    });
}

export function updateApi(base: string, fetcher: typeof fetch = (input, init) => fetch(input, init)): UpdateApi {
    return {
        status: () => call(fetcher, base, "GET", "/api/update"),
        check: (manual) => call(fetcher, base, "POST", "/api/update/check", {manual}),
    };
}

/**
 * Whether another modal is up, read off the DOM: a daisyUI `modal-open`, an
 * open `<dialog>` or anything `aria-modal`. The update dialogs mark themselves
 * `data-update-dialog` so they don't count.
 */
export const OTHER_MODAL_SELECTOR = [".modal-open", "dialog[open]", '[aria-modal="true"]']
    .map((selector) => `${selector}:not([data-update-dialog]):not([data-update-dialog] *)`)
    .join(", ");

export function otherModalOpen(root: ParentNode | undefined = typeof document === "undefined" ? undefined : document): boolean {
    return root?.querySelector(OTHER_MODAL_SELECTOR) != null;
}
