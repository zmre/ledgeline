// The sync store: Sync now says its toast and reads the status again; a
// failure is said too; a second press while one runs does nothing.
import {describe, expect, it, vi} from "vitest";
import type {SyncApi} from "./api";
import {NO_SYNC, type SyncRun, type SyncStatus} from "./model";
import {BUSY_POLL_MS, IDLE_POLL_MS, SyncStore} from "./store.svelte";

const AVAILABLE: SyncStatus = {...NO_SYNC, available: true, lastRun: 1_788_264_000};
const RUN: SyncRun = {ok: true, imported: 3, needsPerson: ["source.box"], syncingElsewhere: [], problems: []};

function fake(over: Partial<SyncApi> = {}): SyncApi {
    return {status: vi.fn(async () => AVAILABLE), now: vi.fn(async () => RUN), ...over};
}

describe("the sync store", () => {
    it("reads the status, and none on a failure", async () => {
        const store = new SyncStore(fake());
        await store.refresh();
        expect(store.status).toEqual(AVAILABLE);
        expect(store.canSync).toBe(true);
        const broken = new SyncStore(fake({status: vi.fn(async () => Promise.reject(new Error("gone")))}));
        vi.spyOn(console, "warn").mockImplementation(() => {});
        await broken.refresh();
        expect(broken.status).toEqual(NO_SYNC);
        expect(broken.canSync).toBe(false);
    });

    it("says what Sync now did, then reads the status again", async () => {
        const api = fake();
        const store = new SyncStore(api);
        const said = vi.fn();
        await store.syncNow(said);
        expect(said).toHaveBeenCalledWith({text: "Imported 3 · 1 needs attention — open Ledgeline", kind: "info"});
        expect(api.status).toHaveBeenCalled();
        expect(store.busy).toBe(false);
    });

    it("says a refused Sync now as an error", async () => {
        const store = new SyncStore(fake({now: vi.fn(async () => Promise.reject(new Error("these books have no sync set up")))}));
        const said = vi.fn();
        await store.syncNow(said);
        expect(said).toHaveBeenCalledWith({text: "Sync failed: these books have no sync set up", kind: "error"});
    });

    it("runs one Sync now at a time, and polls faster meanwhile", async () => {
        let finish: (run: SyncRun) => void = () => {};
        const api = fake({now: vi.fn(() => new Promise<SyncRun>((resolve) => (finish = resolve)))});
        const store = new SyncStore(api);
        await store.refresh();
        expect(store.pollDelay()).toBe(IDLE_POLL_MS);
        const first = store.syncNow(() => {});
        expect(store.running).toBe(true);
        expect(store.canSync).toBe(false);
        expect(store.pollDelay()).toBe(BUSY_POLL_MS);
        await store.syncNow(() => {});
        expect(api.now).toHaveBeenCalledTimes(1);
        finish(RUN);
        await first;
        expect(store.running).toBe(false);
    });
});
