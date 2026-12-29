// The theme and text size, shared with Ledgeline and the invoicer through
// `ui-prefs.toml` (`GET`/`PATCH /api/ui-prefs`, Ledgeline's shapes). The theme
// saves at once, the scale after a short pause (zoom keys come in bursts).
// Also Ledgeline's `autoSync` ("Keep dashboards updated"), which a folder's
// `ledgeline.toml` may pin (`localKeys`), and then can't be changed here.
// And the external editor's two keys, this computer's only (a folder's file
// can't set them), saved at once. So are the update check's two keys
// (`checkForUpdates`, `skippedUpdateVersion`), whose answer covers every app.
import {authHeaders} from "#ui/api/client.js";
import {EXTERNAL_EDITOR_COMMAND_KEY, EXTERNAL_EDITOR_KEY} from "#ui/externalEditor/externalEditor.js";
import type {AppearancePrefs} from "#ui/theme/appearance.svelte.js";
import {DEFAULT_THEME_PREF} from "#ui/theme/catalog.js";
import {DEFAULT_SCALE} from "#ui/theme/scale.js";
import {CHECK_PREF_DEFAULT, isCheckPref, type CheckPref} from "#ui/update/update.js";

/** The effective preferences, and the keys the open folder's `ledgeline.toml` sets. */
export interface UiPrefsWire {
    prefs: Record<string, unknown>;
    localKeys: string[];
}

export interface UiPrefsApi {
    load: () => Promise<UiPrefsWire>;
    patch: (values: Record<string, unknown>) => Promise<UiPrefsWire>;
}

async function request(method: string, body?: unknown): Promise<UiPrefsWire> {
    const response = await fetch("/api/ui-prefs", {
        method,
        headers: authHeaders(
            body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"},
            "/api/ui-prefs"
        ),
        body: body === undefined ? undefined : JSON.stringify(body),
        keepalive: method !== "GET",
    });
    if (!response.ok) throw new Error(`${method} /api/ui-prefs: HTTP ${response.status}`);
    return wireOf(await response.json());
}

/** A `/api/ui-prefs` body as the wire, whatever it holds. */
export function wireOf(parsed: unknown): UiPrefsWire {
    const body = typeof parsed === "object" && parsed !== null ? (parsed as {prefs?: unknown; localKeys?: unknown}) : {};
    const prefs = typeof body.prefs === "object" && body.prefs !== null ? (body.prefs as Record<string, unknown>) : {};
    const localKeys = Array.isArray(body.localKeys) ? body.localKeys.filter((k): k is string => typeof k === "string") : [];
    return {prefs, localKeys};
}

export const httpUiPrefsApi: UiPrefsApi = {
    load: () => request("GET"),
    patch: (values) => request("PATCH", values),
};

/** Ledgeline's automatic sync, shown in Reporter as "Keep dashboards updated". */
export const AUTO_SYNC = "autoSync";

export const SCALE_SAVE_MS = 400;

export class UiPrefs implements AppearancePrefs {
    #theme = $state<string>(DEFAULT_THEME_PREF);
    #uiScale = $state(DEFAULT_SCALE);
    #ready = $state(false);
    #autoSync = $state(false);
    #autoSyncPinned = $state(false);
    #externalEditor = $state(false);
    #externalEditorCommand = $state<string | null>(null);
    #checkForUpdates = $state<CheckPref>(CHECK_PREF_DEFAULT);
    readonly #api: UiPrefsApi;
    #timer: ReturnType<typeof setTimeout> | undefined;
    /** Saves still going, and a count that moves when one starts or ends. */
    #saving = 0;
    #saveMoves = 0;

    constructor(api: UiPrefsApi = httpUiPrefsApi) {
        this.#api = api;
    }

    get theme(): string {
        return this.#theme;
    }
    set theme(id: string) {
        if (id === this.#theme) return;
        this.#theme = id;
        void this.#api.patch({theme: id}).catch((error: unknown) => console.warn("ui prefs:", error));
    }

    get uiScale(): number {
        return this.#uiScale;
    }
    set uiScale(percent: number) {
        const next = Number.isFinite(percent) ? Math.round(percent) : DEFAULT_SCALE;
        if (next === this.#uiScale) return;
        this.#uiScale = next;
        clearTimeout(this.#timer);
        this.#timer = setTimeout(() => void this.#api.patch({uiScale: next}).catch((error: unknown) => console.warn("ui prefs:", error)), SCALE_SAVE_MS);
    }

    /** "Keep dashboards updated": the global `autoSync`, unless the folder pins it. */
    get autoSync(): boolean {
        return this.#autoSync;
    }

    /** The open folder's `ledgeline.toml` sets `autoSync`: the toggle can't change it. */
    get autoSyncPinned(): boolean {
        return this.#autoSyncPinned;
    }

    /** Turn "Keep dashboards updated" on or off (the global `autoSync`, shared with Ledgeline). */
    async setAutoSync(on: boolean): Promise<void> {
        if (this.#autoSyncPinned) return;
        const was = this.#autoSync;
        this.#autoSync = on;
        try {
            this.#adopt(await this.#save({[AUTO_SYNC]: on}));
        } catch (error) {
            this.#autoSync = was;
            throw error;
        }
    }

    /** Read `autoSync` and its pin again (another folder may pin it). */
    async refreshAutoSync(): Promise<void> {
        try {
            const {wire, current} = await this.#read();
            if (current) this.#adopt(wire);
        } catch (error) {
            console.warn("ui prefs:", error);
        }
    }

    /** Open the report's markdown in the user's own editor (off by default). */
    get externalEditor(): boolean {
        return this.#externalEditor;
    }

    /** The editor's command (`neovide {filename} +{linenum}`); null means `$VISUAL`. */
    get externalEditorCommand(): string | null {
        return this.#externalEditorCommand;
    }

    /** Resolves once the engine has it; on a failure the old value comes back and it throws. */
    async setExternalEditor(on: boolean): Promise<void> {
        const was = this.#externalEditor;
        this.#externalEditor = on;
        try {
            this.#adopt(await this.#save({[EXTERNAL_EDITOR_KEY]: on}));
        } catch (error) {
            this.#externalEditor = was;
            throw error;
        }
    }

    async setExternalEditorCommand(command: string | null): Promise<void> {
        const was = this.#externalEditorCommand;
        this.#externalEditorCommand = command;
        try {
            this.#adopt(await this.#save({[EXTERNAL_EDITOR_COMMAND_KEY]: command}));
        } catch (error) {
            this.#externalEditorCommand = was;
            throw error;
        }
    }

    /** Check for a newer release on startup; "ask" until answered, in any of the apps. */
    get checkForUpdates(): CheckPref {
        return this.#checkForUpdates;
    }

    /**
     * Resolves once the engine has it (it refuses an unasked check until the
     * pref is "on"). A failed save throws and keeps the answer until the next
     * launch, so the question isn't asked again straight away.
     */
    async setCheckForUpdates(pref: CheckPref): Promise<void> {
        this.#checkForUpdates = pref;
        this.#adopt(await this.#save({checkForUpdates: pref}));
    }

    /** "Skip this version". The engine compares it, so it isn't kept here. */
    async setSkippedUpdateVersion(version: string): Promise<void> {
        this.#adopt(await this.#save({skippedUpdateVersion: version}));
    }

    async #save(values: Record<string, unknown>): Promise<UiPrefsWire> {
        this.#saving += 1;
        this.#saveMoves += 1;
        try {
            return await this.#api.patch(values);
        } finally {
            this.#saving -= 1;
            this.#saveMoves += 1;
        }
    }

    /**
     * Read the preferences. Not `current` when a save overlapped the read: it
     * may hold the values from before the save, whose own answer is newer.
     */
    async #read(): Promise<{wire: UiPrefsWire; current: boolean}> {
        const moves = this.#saveMoves;
        const wire = await this.#api.load();
        return {wire, current: this.#saving === 0 && moves === this.#saveMoves};
    }

    #adopt(wire: UiPrefsWire): void {
        this.#autoSync = wire.prefs[AUTO_SYNC] === true;
        this.#autoSyncPinned = wire.localKeys.includes(AUTO_SYNC);
        this.#externalEditor = wire.prefs[EXTERNAL_EDITOR_KEY] === true;
        if (isCheckPref(wire.prefs.checkForUpdates)) this.#checkForUpdates = wire.prefs.checkForUpdates;
        const command = wire.prefs[EXTERNAL_EDITOR_COMMAND_KEY];
        this.#externalEditorCommand = typeof command === "string" && command !== "" ? command : null;
    }

    get uiPrefsReady(): boolean {
        return this.#ready;
    }

    async load(): Promise<void> {
        try {
            const {wire, current} = await this.#read();
            const prefs = wire.prefs;
            if (typeof prefs.theme === "string") this.#theme = prefs.theme;
            if (typeof prefs.uiScale === "number") this.#uiScale = prefs.uiScale;
            if (current) this.#adopt(wire);
        } catch (error) {
            console.warn("ui prefs:", error);
        } finally {
            this.#ready = true;
        }
    }
}

export const uiPrefs = new UiPrefs();
