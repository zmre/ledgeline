// "Keep dashboards updated": it saves Ledgeline's global `autoSync`, and a
// folder's pin shows and can't be changed.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";
import * as syncApi from "#lib/sync/api.js";
import {NO_SYNC} from "#lib/sync/model.js";
import {UiPrefs, type UiPrefsApi, wireOf} from "#lib/uiPrefs.svelte.js";

const prefs = vi.hoisted(() => ({current: null as unknown}));

vi.mock("#lib/sync/api.js", () => ({httpSyncApi: {status: vi.fn(), now: vi.fn()}}));
vi.mock("#lib/uiPrefs.svelte.js", async (importOriginal) => {
    const real = await importOriginal<typeof import("#lib/uiPrefs.svelte.js")>();
    return {
        ...real,
        get uiPrefs() {
            return prefs.current;
        },
    };
});

const KeepUpdated = (await import("./KeepUpdated.svelte")).default;

function fakeApi(wire: {prefs: Record<string, unknown>; localKeys: string[]}): UiPrefsApi & {patch: ReturnType<typeof vi.fn>} {
    let current = wire;
    return {
        load: vi.fn(async () => current),
        patch: vi.fn(async (values: Record<string, unknown>) => {
            const pinned = current.localKeys.includes("autoSync");
            current = {...current, prefs: {...current.prefs, ...(pinned ? {} : values)}};
            return current;
        }),
    };
}

async function settle(): Promise<void> {
    for (let i = 0; i < 5; i++) await tick();
}

beforeEach(() => {
    vi.mocked(syncApi.httpSyncApi.status).mockResolvedValue({...NO_SYNC, available: true});
});

describe("Keep dashboards updated", () => {
    it("saves the global autoSync", async () => {
        const api = fakeApi({prefs: {autoSync: false}, localKeys: []});
        prefs.current = new UiPrefs(api);
        render(KeepUpdated);
        await settle();
        const toggle = screen.getByTestId<HTMLInputElement>("keep-updated");
        expect(toggle.checked).toBe(false);
        expect(toggle.disabled).toBe(false);
        await fireEvent.click(toggle);
        await settle();
        expect(api.patch).toHaveBeenCalledWith({autoSync: true});
        expect(toggle.checked).toBe(true);
    });

    it("shows a folder's pin and leaves it alone", async () => {
        const api = fakeApi({prefs: {autoSync: true}, localKeys: ["autoSync"]});
        prefs.current = new UiPrefs(api);
        render(KeepUpdated);
        await settle();
        const toggle = screen.getByTestId<HTMLInputElement>("keep-updated");
        expect(toggle.checked).toBe(true);
        expect(toggle.disabled).toBe(true);
        expect(screen.getByTestId("keep-updated-pinned").textContent).toContain("ledgeline.toml");
        await (prefs.current as UiPrefs).setAutoSync(false);
        expect(api.patch).not.toHaveBeenCalled();
    });

    it("reads localKeys off the wire, whatever else it holds", () => {
        expect(wireOf({prefs: {autoSync: true}, localKeys: ["autoSync", 3]})).toEqual({prefs: {autoSync: true}, localKeys: ["autoSync"]});
        expect(wireOf(null)).toEqual({prefs: {}, localKeys: []});
    });
});
