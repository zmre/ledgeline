// A read of the preferences that overlaps a save is out of date: its answer
// must not undo what was just chosen.
import {describe, expect, it, vi} from "vitest";
import {UiPrefs, type UiPrefsWire} from "./uiPrefs.svelte.js";

const wire = (autoSync: boolean): UiPrefsWire => ({prefs: {autoSync}, localKeys: []});

function deferred<T>(): {promise: Promise<T>; resolve: (value: T) => void; reject: (error: Error) => void} {
    let resolve!: (value: T) => void;
    let reject!: (error: Error) => void;
    const promise = new Promise<T>((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return {promise, resolve, reject};
}

describe("a read that overlaps a save", () => {
    it("is dropped when it started before the save and answers after it", async () => {
        const read = deferred<UiPrefsWire>();
        const prefs = new UiPrefs({load: () => read.promise, patch: vi.fn(async () => wire(true))});
        const reading = prefs.refreshAutoSync();
        await prefs.setAutoSync(true);
        read.resolve(wire(false));
        await reading;
        expect(prefs.autoSync).toBe(true);
    });

    it("is dropped when it answers while the save is still going", async () => {
        const save = deferred<UiPrefsWire>();
        const prefs = new UiPrefs({load: async () => wire(false), patch: () => save.promise});
        const saving = prefs.setAutoSync(true);
        await prefs.refreshAutoSync();
        expect(prefs.autoSync).toBe(true);
        save.resolve(wire(true));
        await saving;
        expect(prefs.autoSync).toBe(true);
    });

    it("is dropped at startup too, and the app is still ready", async () => {
        const read = deferred<UiPrefsWire>();
        const prefs = new UiPrefs({load: () => read.promise, patch: vi.fn(async () => wire(true))});
        const loading = prefs.load();
        await prefs.setAutoSync(true);
        read.resolve(wire(false));
        await loading;
        expect(prefs.autoSync).toBe(true);
        expect(prefs.uiPrefsReady).toBe(true);
    });

    it("doesn't stop later reads, after a save that worked or one that failed", async () => {
        let current = wire(false);
        const patch = vi.fn(async () => (current = wire(true)));
        const prefs = new UiPrefs({load: async () => current, patch});
        await prefs.setAutoSync(true);
        current = wire(false);
        await prefs.refreshAutoSync();
        expect(prefs.autoSync).toBe(false);

        patch.mockRejectedValueOnce(new Error("disk full"));
        await expect(prefs.setAutoSync(true)).rejects.toThrow("disk full");
        expect(prefs.autoSync).toBe(false);
        current = wire(true);
        await prefs.refreshAutoSync();
        expect(prefs.autoSync).toBe(true);
    });
});
