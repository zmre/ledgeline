// The top bar's sync: hidden without sync, the status and the button with
// it, and a press (or `mod+S`, the same action) syncing and saying the toast.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {app} from "#lib/app.svelte.js";
import {resetActions, runAction} from "#lib/keys/registry.svelte.js";
import * as syncApi from "#lib/sync/api.js";
import {NO_SYNC, type SyncStatus} from "#lib/sync/model.js";
import {syncStore} from "#lib/sync/store.svelte.js";
import SyncButton from "./SyncButton.svelte";

vi.mock("#lib/sync/api.js", () => ({
    httpSyncApi: {
        status: vi.fn(),
        now: vi.fn(),
    },
}));

const api = vi.mocked(syncApi.httpSyncApi);
const NOW = Math.floor(Date.now() / 1000);
const AVAILABLE: SyncStatus = {...NO_SYNC, available: true, lastRun: NOW - 2 * 3600 - 30};

async function settle(): Promise<void> {
    for (let i = 0; i < 5; i++) await tick();
}

beforeEach(() => {
    api.status.mockReset();
    api.now.mockReset();
    syncStore.status = NO_SYNC;
    app.notice = null;
});
afterEach(() => resetActions());

describe("the top bar's sync", () => {
    it("shows nothing for books without sync", async () => {
        api.status.mockResolvedValue(NO_SYNC);
        render(SyncButton);
        await settle();
        expect(screen.queryByTestId("sync-status")).toBeNull();
        expect(document.querySelector('[data-action="sync-now"]')).toBeNull();
    });

    it("shows when it last synced and what needs Ledgeline", async () => {
        api.status.mockResolvedValue({...AVAILABLE, needsPerson: 2});
        render(SyncButton);
        await settle();
        expect(screen.getByTestId("sync-status").textContent).toContain("Synced 2 h ago");
        expect(screen.getByTestId("sync-status").textContent).toContain("2 to check in Ledgeline");
        const button = document.querySelector<HTMLButtonElement>('[data-action="sync-now"]');
        expect(button?.disabled).toBe(false);
        expect(button?.title).toContain("Sync now");
    });

    it("says another device is syncing", async () => {
        api.status.mockResolvedValue({...AVAILABLE, syncingElsewhere: true});
        render(SyncButton);
        await settle();
        expect(screen.getByTestId("sync-status").textContent).toContain("Syncing on another device");
    });

    it("syncs on a press and says the toast", async () => {
        api.status.mockResolvedValue(AVAILABLE);
        api.now.mockResolvedValue({ok: true, imported: 5, needsPerson: ["source.a", "source.b"], syncingElsewhere: [], problems: []});
        render(SyncButton);
        await settle();
        const button = document.querySelector<HTMLButtonElement>('[data-action="sync-now"]');
        expect(button).not.toBeNull();
        await fireEvent.click(button as HTMLButtonElement);
        await settle();
        expect(api.now).toHaveBeenCalledTimes(1);
        expect(app.notice).toEqual({kind: "info", text: "Imported 5 · 2 need attention — open Ledgeline"});
    });

    it("runs from the keymap's action too, and shows Syncing… meanwhile", async () => {
        api.status.mockResolvedValue(AVAILABLE);
        let finish: () => void = () => {};
        api.now.mockReturnValue(
            new Promise((resolve) => (finish = () => resolve({ok: true, imported: 0, needsPerson: [], syncingElsewhere: [], problems: []})))
        );
        render(SyncButton);
        await settle();
        runAction("sync-now");
        await settle();
        expect(screen.getByTestId("sync-status").textContent).toContain("Syncing…");
        finish();
        await settle();
        expect(app.notice?.text).toBe("Nothing new");
    });
});
