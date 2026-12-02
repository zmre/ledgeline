// The update checker's state (plan 53 WP4): what the engine said, whether the
// "newer version" dialog was answered this launch, and the answers the dialogs
// and Settings give. One instance per app (each app's `update/store`), handed
// the app's own prefs and engine address; the rules for when a dialog shows are
// the pure ones in `update.ts`.
//
// Memory only, like the engine's side (U7): a reload asks the engine again,
// which never goes to the network for a GET.

import {MAX_POLLS, POLL_DELAY_MS, shouldPoll, UNAVAILABLE, UpdateRequestError, updateApi, type CheckPref, type UpdateApi, type UpdateStatus} from "./update.js";

/** The two prefs, as the app keeps them. The setters resolve once the engine has the value. */
export interface UpdatePrefs {
    readonly checkForUpdates: CheckPref;
    setCheckForUpdates(pref: "on" | "off"): Promise<void>;
    setSkippedUpdateVersion(version: string): Promise<void>;
}

export interface UpdateCheckerOptions {
    /** The engine's origin ("" for this page's), or null while there is none to ask. */
    base: () => string | null;
    prefs: UpdatePrefs;
    /** The product name in the dialog: "Ledgeline", "Ledgeline Invoicer". */
    appName: string;
    /** The crate `cargo install` names (U10). */
    crate: string;
    /** For tests: the requests, the poll delay and count. */
    api?: (base: string) => UpdateApi;
    pollDelayMs?: number;
    maxPolls?: number;
}

/** What Settings' Check now shows under the button. */
export type CheckOutcome = {kind: "status"; status: UpdateStatus} | {kind: "error"; message: string};

export class UpdateChecker {
    /** The engine's last answer; null before the first one. */
    status = $state<UpdateStatus | null>(null);
    /** The available dialog was answered (Not now, Open download page) or Check now already said it. */
    dismissed = $state(false);
    /** A Check now (or the consent's first check) is under way. */
    checking = $state(false);
    /** Settings' inline result of the last Check now; null before one. */
    outcome = $state<CheckOutcome | null>(null);

    readonly appName: string;
    readonly crate: string;
    readonly #options: UpdateCheckerOptions;
    #timer: ReturnType<typeof setTimeout> | undefined;
    #polls = 0;
    #startedFor: string | null = null;

    constructor(options: UpdateCheckerOptions) {
        this.#options = options;
        this.appName = options.appName;
        this.crate = options.crate;
    }

    get pref(): CheckPref {
        return this.#options.prefs.checkForUpdates;
    }

    /** Whether the engine can check at all; false until it has said so. */
    get available(): boolean {
        return this.status !== null && this.status.state !== "unavailable";
    }

    #api(): UpdateApi | null {
        const base = this.#options.base();
        return base === null ? null : (this.#options.api ?? updateApi)(base);
    }

    /**
     * Ask the engine once for this launch's status, then again a little later
     * while its startup check may still land (U7). Once per engine address;
     * returns the teardown, which cancels a poll still waiting.
     */
    start(): () => void {
        const base = this.#options.base();
        if (base !== null && base !== this.#startedFor) {
            this.#startedFor = base;
            this.#polls = 0;
            void this.#poll();
        }
        return () => {
            this.#stopPolling();
            this.#startedFor = null;
        };
    }

    #stopPolling(): void {
        if (this.#timer !== undefined) clearTimeout(this.#timer);
        this.#timer = undefined;
    }

    async #poll(): Promise<void> {
        await this.refresh();
        if (!shouldPoll(this.status, this.pref, this.#polls, this.#options.maxPolls ?? MAX_POLLS)) return;
        this.#polls += 1;
        this.#stopPolling();
        this.#timer = setTimeout(() => void this.#poll(), this.#options.pollDelayMs ?? POLL_DELAY_MS);
    }

    /** `GET /api/update`. An engine without the route (or no answer) counts as one that cannot check. */
    async refresh(): Promise<void> {
        const api = this.#api();
        if (api === null) return;
        try {
            this.status = await api.status();
        } catch (error) {
            console.warn("update status:", error);
            if (this.status === null) this.status = UNAVAILABLE;
        }
    }

    /**
     * `POST /api/update/check`. `manual` is Settings' Check now (U2), whose
     * answer is shown inline there and so needs no dialog as well. The startup
     * check's failures are silent (U3).
     */
    async check(manual: boolean): Promise<void> {
        const api = this.#api();
        if (api === null || this.checking) return;
        this.checking = true;
        try {
            const status = await api.check(manual);
            this.status = status;
            if (manual) {
                this.dismissed = true;
                this.outcome = {kind: "status", status};
            }
        } catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            if (manual) this.outcome = {kind: "error", message};
            else if (!(error instanceof UpdateRequestError && error.status === 409)) console.warn("update check:", error);
        } finally {
            this.checking = false;
        }
    }

    /**
     * The consent dialog's answer (U1). Yes saves "on" and checks straight
     * away, so the first check needs no restart: the save lands first, since
     * the engine refuses an unasked check while the pref isn't "on".
     */
    async answerConsent(yes: boolean): Promise<void> {
        await this.#options.prefs.setCheckForUpdates(yes ? "on" : "off");
        if (yes) await this.check(false);
    }

    /** Settings' toggle. */
    async setEnabled(on: boolean): Promise<void> {
        await this.#options.prefs.setCheckForUpdates(on ? "on" : "off");
    }

    /** Not now, or the download page was opened: not again this launch. */
    dismiss(): void {
        this.dismissed = true;
    }

    /** Skip this version (U8): it and older never prompt again; a later release does. */
    async skip(): Promise<void> {
        const status = this.status;
        this.dismissed = true;
        if (status === null || status.latest === null) return;
        this.status = {...status, skipped: true};
        await this.#options.prefs.setSkippedUpdateVersion(status.latest);
    }
}
