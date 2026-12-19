// One app's view of the external editor: the engine's last status, and the
// open that `E` (and Reporter's Edit markdown) runs when it is available. One
// instance per app, handed the app's engine address. Memory only: refresh it
// at startup and after either setting is saved.

import {externalEditorApi, UNSUPPORTED, type ExternalEditorApi, type ExternalEditorStatus, type OpenedInEditor} from "./externalEditor.js";

export interface ExternalEditorOptions {
    /** The engine's origin ("" for this page's), or null while there is none to ask. */
    base: () => string | null;
    /** For tests. */
    api?: (base: string) => ExternalEditorApi;
}

export class ExternalEditor {
    /** The engine's last answer; null before the first one. */
    status = $state<ExternalEditorStatus | null>(null);
    /** An open is under way (a held `E` opens once). */
    opening = $state(false);

    readonly #options: ExternalEditorOptions;

    constructor(options: ExternalEditorOptions) {
        this.#options = options;
    }

    /** Whether `E` should open the external editor: the setting is on and the engine found the program. */
    get available(): boolean {
        return this.status?.available === true;
    }

    /** Whether Settings shows the section: this copy of the app can launch programs. */
    get supported(): boolean {
        return this.status?.supported === true;
    }

    #api(): ExternalEditorApi | null {
        const base = this.#options.base();
        return base === null ? null : (this.#options.api ?? externalEditorApi)(base);
    }

    /** `GET /api/external-editor`. An engine without the route counts as one that can't launch. */
    async refresh(): Promise<void> {
        const api = this.#api();
        if (api === null) return;
        try {
            this.status = await api.status();
        } catch (error) {
            console.warn("external editor status:", error);
            this.status = UNSUPPORTED;
        }
    }

    /**
     * `POST /api/external-editor/open`. Resolves to what was opened, or
     * throws an `ExternalEditorError` whose message is for the user. Null
     * while another open is under way or there is no engine.
     */
    async open(target: Readonly<Record<string, unknown>>): Promise<OpenedInEditor | null> {
        const api = this.#api();
        if (api === null || this.opening) return null;
        this.opening = true;
        try {
            return await api.open(target);
        } finally {
            this.opening = false;
        }
    }
}
