// Sync's state in the SPA: the status the top bar shows, refreshed on a
// timer (faster while a run is going) and after the books change, and Sync
// now with its toast.
import type {SyncApi} from "./api.js";
import {httpSyncApi} from "./api.js";
import {NO_SYNC, runToast, type RunToast, type SyncStatus} from "./model.js";

/** How often the status is read: every minute, every 3 s while a run is going. */
export const IDLE_POLL_MS = 60_000;
export const BUSY_POLL_MS = 3_000;

export class SyncStore {
    status = $state<SyncStatus>(NO_SYNC);
    /** A Sync now from this window is in flight. */
    busy = $state(false);
    readonly #api: SyncApi;

    constructor(api: SyncApi = httpSyncApi) {
        this.#api = api;
    }

    /** A run is going, here or in the background. */
    get running(): boolean {
        return this.busy || this.status.running;
    }

    /** Sync now can run: the books have sync, and nothing is running. */
    get canSync(): boolean {
        return this.status.available && !this.running;
    }

    async refresh(): Promise<void> {
        try {
            this.status = await this.#api.status();
        } catch (error) {
            // No folder, or the server is gone: no button.
            this.status = NO_SYNC;
            console.warn("sync status:", error);
        }
    }

    /** Sync now; `say` shows the toast. */
    async syncNow(say: (toast: RunToast) => void): Promise<void> {
        if (this.busy) return;
        this.busy = true;
        try {
            say(runToast(await this.#api.now()));
        } catch (error) {
            say({text: `Sync failed: ${error instanceof Error ? error.message : String(error)}`, kind: "error"});
        } finally {
            this.busy = false;
            await this.refresh();
        }
    }

    /** How long until the next status read. */
    pollDelay(): number {
        return this.running ? BUSY_POLL_MS : IDLE_POLL_MS;
    }
}

export const syncStore = new SyncStore();
