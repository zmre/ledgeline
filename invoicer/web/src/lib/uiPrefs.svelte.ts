// The UI prefs the invoicer shares with Ledgeline:
// the theme and text size, and three of the payment-matching settings. They live
// in the shared `ui-prefs.toml`, or in the open books' `ledgeline.toml` for a
// key pinned to them ("Use for these books only").
//
// - The theme saves at once, the text size after a short pause (zoom keys
//   come in bursts), one save at a time and in order, so an older scale never
//   lands after a newer one. A save still waiting goes out as the page hides.
// - The matching settings are part of the Settings page's form: they change
//   only on Save (`saveMatching`).
// - The sidebar's Library section, open or closed (`sidebarLibraryOpen`, the
//   invoicer's own view state), saves at once, as the theme does.
// - Whether the round timer button shows (`timerButton`, the invoicer's own,
//   on unless turned off), set on Settings → Appearance; saves at once too.
//   So do what a running timer's figure counts (`time.running-shows`, shared
//   with Ledgeline Timer) and the answer to "Keep the timer in the menu
//   bar?" (`menuBarTimer`, `ask` until answered).
// - The update check's two keys (`checkForUpdates`,
//   `skippedUpdateVersion`), app-wide and shared with Ledgeline, so one answer
//   covers both apps. They save at once, and their setters resolve once the
//   engine has them.
// - The external editor's two keys (`externalEditor`, `externalEditorCommand`),
//   this computer's only (a books folder's file can't set them). They save at
//   once, as the update check's do.
// - `pin` keeps a key for these books alone (`POST /api/ui-prefs/pin`), or
//   stops; the answer is the effective prefs, adopted as they come back.
//
// The layout hands this store to `useAppearance`, so the zoom keys and the
// View menu step the saved scale.
import {authHeaders} from "#ui/api/client.js";
import {DEFAULT_THEME_PREF} from "#ui/theme/catalog.js";
import {DEFAULT_SCALE} from "#ui/theme/scale.js";
import type {AppearancePrefs} from "#ui/theme/appearance.svelte.js";
import {CHECK_PREF_DEFAULT, isCheckPref, type CheckPref} from "#ui/update/update.js";
import type {UpdatePrefs} from "#ui/update/checker.svelte.js";
import {EXTERNAL_EDITOR_COMMAND_KEY, EXTERNAL_EDITOR_KEY} from "#ui/externalEditor/externalEditor.js";
import {send} from "./editorApi.js";
import {cleanMatching, defaultMatching, MATCHING_KEYS, type Matching, type MatchingKey} from "./matching.js";
import {DEFAULT_RUNNING_SHOWS, isRunningShows, type RunningShows} from "./time/track/format.js";

export {MATCHING_KEYS, type Matching, type MatchingKey};

/** The answer to "Keep the timer in the menu bar?": not yet, yes (opened), or no. */
export type MenuBarChoice = "ask" | "on" | "off";

const isMenuBarChoice = (value: unknown): value is MenuBarChoice => value === "ask" || value === "on" || value === "off";

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);

/** Every key this app may pin to the books. */
export type PinnableKey = "theme" | "uiScale" | MatchingKey;

/** `GET`, `PATCH /api/ui-prefs` and the pin's answer. */
export interface UiPrefsAnswer {
    prefs: Record<string, unknown>;
    /** `browser`: the prefs live in the browser, so nothing can be pinned. */
    storage?: "files" | "browser";
    /** The keys the open books' own file sets. */
    localKeys?: string[];
    issues?: unknown[];
}

/** The requests the store makes; the test passes its own. */
export interface UiPrefsApi {
    load: () => Promise<UiPrefsAnswer>;
    patch: (values: Record<string, unknown>) => Promise<UiPrefsAnswer>;
    pin: (key: PinnableKey, pinned: boolean) => Promise<UiPrefsAnswer>;
    /** A last save that outlives the page (`keepalive`). */
    beacon: (values: Record<string, unknown>) => void;
}

const isAnswer = (body: unknown): boolean => typeof body === "object" && body !== null && "prefs" in body;

/** A scale as a whole percent (the server keeps a hand edit's 50–300; the UI steps between 70 and 200). */
const wholeScale = (percent: number): number => (Number.isFinite(percent) ? Math.round(percent) : DEFAULT_SCALE);

/** The server's API. */
export const httpUiPrefsApi: UiPrefsApi = {
    load: () => send<UiPrefsAnswer>("GET", "/api/ui-prefs", isAnswer),
    patch: (values) => send<UiPrefsAnswer>("PATCH", "/api/ui-prefs", isAnswer, values),
    pin: (key, pinned) => send<UiPrefsAnswer>("POST", "/api/ui-prefs/pin", isAnswer, {key, pinned}),
    beacon: (values) => {
        const headers = authHeaders({"Content-Type": "application/json"}, "/api/ui-prefs");
        void fetch("/api/ui-prefs", {method: "PATCH", headers, body: JSON.stringify(values), keepalive: true}).catch(() => undefined);
    },
};

/** How long the text size waits for the next zoom step before it is saved. */
export const SCALE_SAVE_MS = 400;

export class UiPrefs implements AppearancePrefs, UpdatePrefs {
    #theme = $state<string>(DEFAULT_THEME_PREF);
    #checkForUpdates = $state<CheckPref>(CHECK_PREF_DEFAULT);
    #skippedUpdateVersion = $state<string | null>(null);
    #externalEditor = $state(false);
    #externalEditorCommand = $state<string | null>(null);
    #uiScale = $state(DEFAULT_SCALE);
    #libraryOpen = $state(false);
    #timerButton = $state(true);
    #runningShows = $state<RunningShows>(DEFAULT_RUNNING_SHOWS);
    #menuBarTimer = $state<MenuBarChoice>("ask");
    #ready = $state(false);
    #storage = $state<"files" | "browser" | null>(null);
    #localKeys = $state<string[]>([]);
    /** The matching settings as saved. */
    matching = $state<Matching>(defaultMatching());
    /** Why the last save or pin didn't go through, in words; null when it did. */
    failure = $state<string | null>(null);

    readonly #api: UiPrefsApi;
    readonly #debounceMs: number;
    #pending: Record<string, unknown> = {};
    #timer: ReturnType<typeof setTimeout> | undefined;
    #saving: Promise<void> = Promise.resolve();

    constructor(api: UiPrefsApi = httpUiPrefsApi, debounceMs = SCALE_SAVE_MS) {
        this.#api = api;
        this.#debounceMs = debounceMs;
    }

    get theme(): string {
        return this.#theme;
    }
    set theme(id: string) {
        if (id === this.#theme) return;
        this.#theme = id;
        this.#queue({theme: id}, 0);
    }

    get uiScale(): number {
        return this.#uiScale;
    }
    set uiScale(percent: number) {
        const next = wholeScale(percent);
        if (next === this.#uiScale) return;
        this.#uiScale = next;
        this.#queue({uiScale: next}, this.#debounceMs);
    }

    /** Whether the sidebar's Library section is open (closed by default). */
    get libraryOpen(): boolean {
        return this.#libraryOpen;
    }
    set libraryOpen(open: boolean) {
        if (open === this.#libraryOpen) return;
        this.#libraryOpen = open;
        this.#queue({sidebarLibraryOpen: open}, 0);
    }

    /** Whether the round timer button shows (on unless turned off). */
    get timerButton(): boolean {
        return this.#timerButton;
    }
    set timerButton(shown: boolean) {
        if (shown === this.#timerButton) return;
        this.#timerButton = shown;
        this.#queue({timerButton: shown}, 0);
    }

    /** What a running timer's figure counts (`time.running-shows`): the account's time today unless changed. */
    get runningShows(): RunningShows {
        return this.#runningShows;
    }
    set runningShows(shows: RunningShows) {
        if (shows === this.#runningShows) return;
        this.#runningShows = shows;
        this.#queue({time: {"running-shows": shows}}, 0);
    }

    /** The answer to "Keep the timer in the menu bar?" (`menuBarTimer`): "ask" until answered. */
    get menuBarTimer(): MenuBarChoice {
        return this.#menuBarTimer;
    }
    set menuBarTimer(choice: MenuBarChoice) {
        if (choice === this.#menuBarTimer) return;
        this.#menuBarTimer = choice;
        this.#queue({menuBarTimer: choice}, 0);
    }

    /** Check for a newer release on startup; "ask" until answered. */
    get checkForUpdates(): CheckPref {
        return this.#checkForUpdates;
    }
    /** Saved at once; resolves once the engine has it (it refuses an unasked check until the pref is "on"). */
    async setCheckForUpdates(pref: CheckPref): Promise<void> {
        this.#checkForUpdates = pref;
        this.#queue({checkForUpdates: pref}, 0);
        await this.#saving;
    }

    /** The release "Skip this version" was pressed on, or null. */
    get skippedUpdateVersion(): string | null {
        return this.#skippedUpdateVersion;
    }
    async setSkippedUpdateVersion(version: string): Promise<void> {
        this.#skippedUpdateVersion = version;
        this.#queue({skippedUpdateVersion: version}, 0);
        await this.#saving;
    }

    /** Open files in the user's own editor (off by default). */
    get externalEditor(): boolean {
        return this.#externalEditor;
    }
    async setExternalEditor(on: boolean): Promise<void> {
        this.#externalEditor = on;
        this.#queue({[EXTERNAL_EDITOR_KEY]: on}, 0);
        await this.#saving;
    }

    /** The editor's command (`neovide {filename} +{linenum}`); null means `$VISUAL`. */
    get externalEditorCommand(): string | null {
        return this.#externalEditorCommand;
    }
    async setExternalEditorCommand(command: string | null): Promise<void> {
        this.#externalEditorCommand = command;
        this.#queue({[EXTERNAL_EDITOR_COMMAND_KEY]: command}, 0);
        await this.#saving;
    }

    /** False until the saved prefs have loaded (the first-paint cache waits for it). */
    get uiPrefsReady(): boolean {
        return this.#ready;
    }

    /** Whether a setting can be kept for the open books alone (not in browser mode). */
    get canPin(): boolean {
        return this.#storage === "files";
    }

    isPinned(key: PinnableKey): boolean {
        return this.#localKeys.includes(key);
    }

    /** Read the saved prefs (on start, and when a settings file changes on disk). */
    async load(): Promise<void> {
        try {
            this.#adopt(await this.#api.load());
        } catch (error) {
            console.warn("ui prefs:", error);
        } finally {
            this.#ready = true;
        }
    }

    /** Save the matching settings that changed (the Settings page's Save). Throws why not. */
    async saveMatching(values: Partial<Matching>): Promise<void> {
        const changed = Object.fromEntries(MATCHING_KEYS.filter((k) => k in values && values[k] !== this.matching[k]).map((k) => [k, values[k]]));
        if (Object.keys(changed).length === 0) return;
        await this.flush();
        this.#adopt(await this.#api.patch(changed));
    }

    /** Keep `key` for these books only, or stop; false (with `failure` set) when it didn't. */
    async pin(key: PinnableKey, pinned: boolean): Promise<boolean> {
        if (!this.canPin) return false;
        await this.flush();
        try {
            this.#adopt(await this.#api.pin(key, pinned));
            this.failure = null;
            return true;
        } catch (error) {
            this.failure = `This setting couldn't be ${pinned ? "kept for these books" : "shared again"}: ${error instanceof Error ? error.message : String(error)}`;
            return false;
        }
    }

    /** Send what is waiting now, and wait for every save under way. */
    async flush(): Promise<void> {
        this.#cancelTimer();
        this.#send();
        await this.#saving;
    }

    /** As the page hides or unloads, send what is waiting with a request that outlives it. Returns the teardown. */
    flushWhenLeaving(target: Window = window): () => void {
        const leave = (): void => {
            this.#cancelTimer();
            if (Object.keys(this.#pending).length === 0) return;
            this.#api.beacon(this.#pending);
            this.#pending = {};
        };
        const onVisibility = (): void => {
            if (target.document.visibilityState === "hidden") leave();
        };
        target.addEventListener("pagehide", leave);
        target.document.addEventListener("visibilitychange", onVisibility);
        return () => {
            target.removeEventListener("pagehide", leave);
            target.document.removeEventListener("visibilitychange", onVisibility);
        };
    }

    #adopt(answer: UiPrefsAnswer): void {
        const prefs = answer.prefs ?? {};
        // A value still waiting to be saved is newer than the answer.
        if (typeof prefs.theme === "string" && !("theme" in this.#pending)) this.#theme = prefs.theme;
        if (typeof prefs.uiScale === "number" && !("uiScale" in this.#pending)) this.#uiScale = wholeScale(prefs.uiScale);
        if (typeof prefs.sidebarLibraryOpen === "boolean" && !("sidebarLibraryOpen" in this.#pending)) this.#libraryOpen = prefs.sidebarLibraryOpen;
        if (typeof prefs.timerButton === "boolean" && !("timerButton" in this.#pending)) this.#timerButton = prefs.timerButton;
        const time = prefs.time;
        if (isObject(time) && isRunningShows(time["running-shows"]) && !("time" in this.#pending)) this.#runningShows = time["running-shows"];
        if (isMenuBarChoice(prefs.menuBarTimer) && !("menuBarTimer" in this.#pending)) this.#menuBarTimer = prefs.menuBarTimer;
        if (isCheckPref(prefs.checkForUpdates) && !("checkForUpdates" in this.#pending)) this.#checkForUpdates = prefs.checkForUpdates;
        if ("skippedUpdateVersion" in prefs && !("skippedUpdateVersion" in this.#pending)) {
            const skipped = prefs.skippedUpdateVersion;
            this.#skippedUpdateVersion = typeof skipped === "string" && skipped !== "" ? skipped : null;
        }
        if (typeof prefs[EXTERNAL_EDITOR_KEY] === "boolean" && !(EXTERNAL_EDITOR_KEY in this.#pending)) this.#externalEditor = prefs[EXTERNAL_EDITOR_KEY];
        if (EXTERNAL_EDITOR_COMMAND_KEY in prefs && !(EXTERNAL_EDITOR_COMMAND_KEY in this.#pending)) {
            const command = prefs[EXTERNAL_EDITOR_COMMAND_KEY];
            this.#externalEditorCommand = typeof command === "string" && command !== "" ? command : null;
        }
        this.matching = Object.fromEntries(MATCHING_KEYS.map((k) => [k, k in prefs ? cleanMatching(k, prefs[k]) : this.matching[k]])) as Matching;
        if (answer.storage !== undefined) this.#storage = answer.storage;
        if (Array.isArray(answer.localKeys)) this.#localKeys = answer.localKeys.filter((k): k is string => typeof k === "string");
    }

    #queue(values: Record<string, unknown>, delay: number): void {
        this.#pending = {...this.#pending, ...values};
        this.#cancelTimer();
        if (delay === 0) this.#send();
        else this.#timer = setTimeout(() => this.#send(), delay);
    }

    #cancelTimer(): void {
        if (this.#timer !== undefined) clearTimeout(this.#timer);
        this.#timer = undefined;
    }

    #send(): void {
        if (Object.keys(this.#pending).length === 0) return;
        const values = this.#pending;
        this.#pending = {};
        this.#saving = this.#saving.then(async () => {
            try {
                const answer = await this.#api.patch(values);
                if (answer.storage !== undefined) this.#storage = answer.storage;
                if (Array.isArray(answer.localKeys)) this.#localKeys = answer.localKeys.filter((k): k is string => typeof k === "string");
                this.failure = null;
            } catch (error) {
                this.failure = `Your appearance couldn't be saved: ${error instanceof Error ? error.message : String(error)}`;
                console.warn("ui prefs:", error);
            }
        });
    }
}

/** The app's prefs: the layout loads them and applies the appearance from them. */
export const uiPrefs = new UiPrefs();
