// The shared UI prefs: the theme saves at once, the text
// size once a zoom burst settles (and as the page hides), the matching
// settings only on Save, and the books' pin through its own route.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {isVariantId} from "#ui/theme/catalog.js";
import {resolveTheme} from "#ui/theme/resolve.js";
import {DEDUPE_MS, resetZoomForTests, setScaleSink, zoomIn} from "#ui/theme/zoom.svelte.js";
import {type Matching, UiPrefs, type UiPrefsAnswer, type UiPrefsApi} from "./uiPrefs.svelte.js";

function fakeApi(answer: Partial<UiPrefsAnswer> = {}) {
    const body = (prefs: Record<string, unknown> = {}): UiPrefsAnswer => ({
        prefs: {theme: "dracula", uiScale: 125, settlementLookbackDays: 365, settlementToleranceBps: 250, settlementLeadDays: 4, ...prefs},
        storage: "files",
        localKeys: [],
        issues: [],
        ...answer,
    });
    const api = {
        load: vi.fn(() => Promise.resolve(body())),
        patch: vi.fn((values: Record<string, unknown>) => Promise.resolve(body(values))),
        pin: vi.fn((key: string, pinned: boolean) => Promise.resolve({...body(), localKeys: pinned ? [key] : []})),
        beacon: vi.fn(),
    } satisfies UiPrefsApi;
    return api;
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
    vi.useRealTimers();
    resetZoomForTests();
});

describe("COMPONENT UiPrefs", () => {
    it("starts on a theme that resolves in both schemes, and not ready", () => {
        const prefs = new UiPrefs(fakeApi(), 400);
        expect(isVariantId(resolveTheme(prefs.theme, false))).toBe(true);
        expect(isVariantId(resolveTheme(prefs.theme, true))).toBe(true);
        expect(prefs.uiPrefsReady).toBe(false);
        expect(prefs.canPin).toBe(false);
    });

    it("loads the saved theme, scale and matching settings, leaving Ledgeline's tolerance out", async () => {
        const prefs = new UiPrefs(fakeApi(), 400);
        await prefs.load();
        expect([prefs.theme, prefs.uiScale, prefs.uiPrefsReady, prefs.canPin]).toEqual(["dracula", 125, true, true]);
        // The prefs carry `settlementToleranceBps` (Ledgeline's); it does nothing here.
        expect(prefs.matching).toEqual({receivableMatching: "invoice-tag", settlementLookbackDays: 365, settlementLeadDays: 4});
    });

    it("loads how unlinked payments are matched, an unknown choice as the default, and saves a change", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({prefs: {receivableMatching: "fifo"}, storage: "files", localKeys: [], issues: []});
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect(prefs.matching.receivableMatching).toBe("fifo");
        await prefs.saveMatching({receivableMatching: "links"});
        expect(api.patch).toHaveBeenCalledWith({receivableMatching: "links"});
        expect(prefs.matching.receivableMatching).toBe("links");

        api.load.mockResolvedValueOnce({prefs: {receivableMatching: "newest"}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.matching.receivableMatching).toBe("invoice-tag");

        expect(await prefs.pin("receivableMatching", true)).toBe(true);
        expect(api.pin).toHaveBeenCalledWith("receivableMatching", true);
        expect(prefs.isPinned("receivableMatching")).toBe(true);
    });

    it("never sends the tolerance, even when asked to save it", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        await prefs.saveMatching({settlementLeadDays: 6, settlementToleranceBps: 100} as Partial<Matching>);
        expect(api.patch).toHaveBeenCalledWith({settlementLeadDays: 6});
    });

    it("loads and saves whether the sidebar's Library is open, at once", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({prefs: {sidebarLibraryOpen: true}, storage: "files", localKeys: [], issues: []});
        const prefs = new UiPrefs(api, 400);
        expect(prefs.libraryOpen).toBe(false);
        await prefs.load();
        expect(prefs.libraryOpen).toBe(true);
        prefs.libraryOpen = false;
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledWith({sidebarLibraryOpen: false});
        prefs.libraryOpen = false;
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledTimes(1);
    });

    it("shows the timer button unless it was turned off, and saves a change at once", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        expect(prefs.timerButton).toBe(true);
        await prefs.load();
        expect(prefs.timerButton).toBe(true);
        api.load.mockResolvedValueOnce({prefs: {timerButton: false}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.timerButton).toBe(false);
        prefs.timerButton = true;
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledWith({timerButton: true});
        prefs.timerButton = true;
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledTimes(1);
    });

    it("counts the account's time today in a running figure until told otherwise, and saves a change at once under [time]", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        expect(prefs.runningShows).toBe("account");
        api.load.mockResolvedValueOnce({prefs: {time: {"running-shows": "day", step: 5}}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.runningShows).toBe("day");
        api.load.mockResolvedValueOnce({prefs: {time: {"running-shows": "week"}}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.runningShows).toBe("day");
        prefs.runningShows = "session";
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledWith({time: {"running-shows": "session"}});
        prefs.runningShows = "session";
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledTimes(1);
    });

    it("asks about the menu bar timer until answered, and saves the answer at once", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        expect(prefs.menuBarTimer).toBe("ask");
        await prefs.load();
        expect(prefs.menuBarTimer).toBe("ask");
        api.load.mockResolvedValueOnce({prefs: {menuBarTimer: "off"}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.menuBarTimer).toBe("off");
        prefs.menuBarTimer = "on";
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledWith({menuBarTimer: "on"});
        expect(prefs.menuBarTimer).toBe("on");
    });

    it("loads the update check's pref, shared with Ledgeline, and saves an answer at once", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({prefs: {checkForUpdates: "off", skippedUpdateVersion: ""}, storage: "files", localKeys: [], issues: []});
        const prefs = new UiPrefs(api, 400);
        expect([prefs.checkForUpdates, prefs.skippedUpdateVersion]).toEqual(["ask", null]);
        await prefs.load();
        expect([prefs.checkForUpdates, prefs.skippedUpdateVersion]).toEqual(["off", null]);

        // Resolves once the engine has it, with no timer to wait for.
        await prefs.setCheckForUpdates("on");
        expect(api.patch).toHaveBeenLastCalledWith({checkForUpdates: "on"});
        await prefs.setSkippedUpdateVersion("0.5.0");
        expect(api.patch).toHaveBeenLastCalledWith({skippedUpdateVersion: "0.5.0"});
        expect([prefs.checkForUpdates, prefs.skippedUpdateVersion]).toEqual(["on", "0.5.0"]);
    });

    it("loads the external editor's two keys and saves each at once", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({
            prefs: {externalEditor: true, externalEditorCommand: "neovide {filename}"},
            storage: "files",
            localKeys: [],
            issues: [],
        });
        const prefs = new UiPrefs(api, 400);
        expect([prefs.externalEditor, prefs.externalEditorCommand]).toEqual([false, null]);
        await prefs.load();
        expect([prefs.externalEditor, prefs.externalEditorCommand]).toEqual([true, "neovide {filename}"]);

        await prefs.setExternalEditor(false);
        expect(api.patch).toHaveBeenLastCalledWith({externalEditor: false});
        await prefs.setExternalEditorCommand(null);
        expect(api.patch).toHaveBeenLastCalledWith({externalEditorCommand: null});
        expect([prefs.externalEditor, prefs.externalEditorCommand]).toEqual([false, null]);
    });

    it("reads an empty or odd editor command as none, and an odd flag as unchanged", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({prefs: {externalEditor: "yes", externalEditorCommand: ""}, storage: "files", localKeys: [], issues: []});
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect([prefs.externalEditor, prefs.externalEditorCommand]).toEqual([false, null]);
        api.load.mockResolvedValueOnce({prefs: {externalEditorCommand: 7}, storage: "files", localKeys: [], issues: []});
        await prefs.load();
        expect(prefs.externalEditorCommand).toBeNull();
    });

    it("ignores an update-check answer it doesn't know", async () => {
        const api = fakeApi();
        api.load.mockResolvedValueOnce({prefs: {checkForUpdates: "maybe"}, storage: "files", localKeys: [], issues: []});
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect(prefs.checkForUpdates).toBe("ask");
    });

    it("saves the theme at once and the text size after a zoom burst settles", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        prefs.theme = "catppuccin";
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenLastCalledWith({theme: "catppuccin"});

        // The zoom keys step the saved scale through the sink, as the layout wires it.
        setScaleSink(
            (p) => (prefs.uiScale = p),
            () => prefs.uiScale
        );
        zoomIn();
        vi.advanceTimersByTime(DEDUPE_MS);
        zoomIn();
        expect(prefs.uiScale).toBe(125);
        expect(api.patch).toHaveBeenCalledTimes(1);
        await vi.advanceTimersByTimeAsync(400);
        expect(api.patch).toHaveBeenCalledTimes(2);
        expect(api.patch).toHaveBeenLastCalledWith({uiScale: 125});
    });

    it("sends a waiting scale as the page hides, with a request that outlives it", () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        const stop = prefs.flushWhenLeaving(window);
        prefs.uiScale = 150;
        window.dispatchEvent(new Event("pagehide"));
        expect(api.beacon).toHaveBeenCalledWith({uiScale: 150});
        expect(api.patch).not.toHaveBeenCalled();
        stop();
    });

    it("saves only the matching settings that changed", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        await prefs.saveMatching({settlementLookbackDays: 365, settlementLeadDays: 7});
        expect(api.patch).toHaveBeenCalledWith({settlementLeadDays: 7});
        expect(prefs.matching.settlementLeadDays).toBe(7);
    });

    it("says a setting couldn't be saved, whichever it is", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 0);
        await prefs.load();
        api.patch.mockRejectedValueOnce(new Error("the disk is full"));
        prefs.menuBarTimer = "off";
        await vi.waitFor(() => expect(prefs.failure).toBe("This setting couldn't be saved: the disk is full"));
    });

    it("pins a key to these books, and says so when it can't", async () => {
        const api = fakeApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect(await prefs.pin("settlementLeadDays", true)).toBe(true);
        expect(api.pin).toHaveBeenCalledWith("settlementLeadDays", true);
        expect(prefs.isPinned("settlementLeadDays")).toBe(true);

        api.pin.mockRejectedValueOnce(new Error("no ledger file is open"));
        expect(await prefs.pin("theme", true)).toBe(false);
        expect(prefs.failure).toContain("no ledger file is open");
        expect(prefs.isPinned("settlementLeadDays")).toBe(true);
    });

    it("offers no pin when the prefs live in the browser", async () => {
        const api = fakeApi({storage: "browser"});
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect(prefs.canPin).toBe(false);
        expect(await prefs.pin("theme", true)).toBe(false);
        expect(api.pin).not.toHaveBeenCalled();
    });
});

// A change on disk reads the prefs again (the server's `prefs` event: another
// app's save, or this app's own coming back). The read never puts an older
// value back over an edit of this app's that is still being saved.
describe("COMPONENT UiPrefs read again while editing", () => {
    /** A held request and its resolver. */
    function held<T>(): {promise: Promise<T>; resolve: (value: T) => void} {
        let resolve!: (value: T) => void;
        const promise = new Promise<T>((done) => (resolve = done));
        return {promise, resolve};
    }

    /** A fake engine over one saved file: a save lands when its answer does; a read answers the file as it is then. */
    function fileApi(initial: Record<string, unknown> = {theme: "dracula", uiScale: 125}) {
        const file: Record<string, unknown> = {...initial};
        const answer = (): UiPrefsAnswer => ({prefs: {...file}, storage: "files", localKeys: []});
        const api = {
            load: vi.fn(() => Promise.resolve(answer())),
            patch: vi.fn((values: Record<string, unknown>) => {
                Object.assign(file, values);
                return Promise.resolve(answer());
            }),
            pin: vi.fn(() => Promise.resolve(answer())),
            beacon: vi.fn(),
        } satisfies UiPrefsApi;
        return {api, file, answer};
    }

    it("waits for a save under way, so its read is never older than the edit", async () => {
        const {api, file, answer} = fileApi();
        const save = held<UiPrefsAnswer>();
        api.patch.mockImplementationOnce((values) => {
            void save.promise.then(() => Object.assign(file, values));
            return save.promise.then(() => ({...answer(), prefs: {...file, ...values}}));
        });
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        prefs.theme = "nord";
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch).toHaveBeenCalledWith({theme: "nord"});
        // The save's own change comes back as an event while it is under way.
        const reread = prefs.load();
        await vi.advanceTimersByTimeAsync(0);
        expect(api.load).toHaveBeenCalledTimes(1);
        expect(prefs.theme).toBe("nord");
        save.resolve(answer());
        await reread;
        expect(api.load).toHaveBeenCalledTimes(2);
        expect(prefs.theme).toBe("nord");
    });

    it("keeps an edit made while a read is under way, and saves it after", async () => {
        const {api, answer} = fileApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        const read = held<UiPrefsAnswer>();
        api.load.mockReturnValueOnce(read.promise);
        const reread = prefs.load();
        await vi.advanceTimersByTimeAsync(0);
        prefs.theme = "nord";
        prefs.runningShows = "day";
        await vi.advanceTimersByTimeAsync(0);
        // The edits wait for the read, which answers the file from before them.
        expect(api.patch).not.toHaveBeenCalled();
        read.resolve(answer());
        await reread;
        expect([prefs.theme, prefs.runningShows]).toEqual(["nord", "day"]);
        await vi.advanceTimersByTimeAsync(0);
        expect(api.patch.mock.calls.map(([values]) => values)).toEqual([{theme: "nord"}, {time: {"running-shows": "day"}}]);
    });

    it("keeps a text size still waiting for its pause", async () => {
        const {api} = fileApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        prefs.uiScale = 150;
        await prefs.load();
        expect(prefs.uiScale).toBe(150);
        await vi.advanceTimersByTimeAsync(400);
        expect(api.patch).toHaveBeenCalledWith({uiScale: 150});
        await prefs.load();
        expect(prefs.uiScale).toBe(150);
    });

    it("takes another app's change: the Timer's running time and key, Ledgeline's theme", async () => {
        const {api, file} = fileApi();
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect(prefs.timerHotkey).toBeNull();
        Object.assign(file, {time: {"running-shows": "session"}, timer: {hotkey: " ctrl+shift+cmd+space "}, theme: "nord"});
        await prefs.load();
        expect([prefs.runningShows, prefs.timerHotkey, prefs.theme]).toEqual(["session", "ctrl+shift+cmd+space", "nord"]);
        // Taken off again (a hand edit): the Timer's default.
        delete file.timer;
        await prefs.load();
        expect(prefs.timerHotkey).toBeNull();
    });

    it("is ready but not loaded after a read that failed, so nothing asked only until answered is asked", async () => {
        const {api} = fileApi();
        api.load.mockRejectedValueOnce(new Error("offline"));
        const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
        const prefs = new UiPrefs(api, 400);
        await prefs.load();
        expect([prefs.uiPrefsReady, prefs.uiPrefsLoaded]).toEqual([true, false]);
        await prefs.load();
        expect([prefs.uiPrefsReady, prefs.uiPrefsLoaded]).toEqual([true, true]);
        warn.mockRestore();
    });
});
