// The theme and text size, shared with Ledgeline and the invoicer through
// `ui-prefs.toml` (`GET`/`PATCH /api/ui-prefs`, Ledgeline's shapes). The theme
// saves at once, the scale after a short pause (zoom keys come in bursts).
import {authHeaders} from "#ui/api/client.js";
import type {AppearancePrefs} from "#ui/theme/appearance.svelte.js";
import {DEFAULT_THEME_PREF} from "#ui/theme/catalog.js";
import {DEFAULT_SCALE} from "#ui/theme/scale.js";

export interface UiPrefsApi {
    load: () => Promise<Record<string, unknown>>;
    patch: (values: Record<string, unknown>) => Promise<void>;
}

async function request(method: string, body?: unknown): Promise<Record<string, unknown>> {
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
    const parsed: unknown = await response.json();
    const prefs = typeof parsed === "object" && parsed !== null ? (parsed as {prefs?: unknown}).prefs : null;
    return typeof prefs === "object" && prefs !== null ? (prefs as Record<string, unknown>) : {};
}

export const httpUiPrefsApi: UiPrefsApi = {
    load: () => request("GET"),
    patch: async (values) => {
        await request("PATCH", values);
    },
};

export const SCALE_SAVE_MS = 400;

export class UiPrefs implements AppearancePrefs {
    #theme = $state<string>(DEFAULT_THEME_PREF);
    #uiScale = $state(DEFAULT_SCALE);
    #ready = $state(false);
    readonly #api: UiPrefsApi;
    #timer: ReturnType<typeof setTimeout> | undefined;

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

    get uiPrefsReady(): boolean {
        return this.#ready;
    }

    async load(): Promise<void> {
        try {
            const prefs = await this.#api.load();
            if (typeof prefs.theme === "string") this.#theme = prefs.theme;
            if (typeof prefs.uiScale === "number") this.#uiScale = prefs.uiScale;
        } catch (error) {
            console.warn("ui prefs:", error);
        } finally {
            this.#ready = true;
        }
    }
}

export const uiPrefs = new UiPrefs();
