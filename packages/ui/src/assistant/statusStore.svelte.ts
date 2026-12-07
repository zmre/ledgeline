// Whether the assistant exists (plan 49 A1): `GET /api/ai/status`, loaded once
// per engine connection by the root layout and again after every Settings
// change. While `enabled` is false nothing outside Settings shows: no button,
// no shortcut, no key-help row, no panel.
//
// Each app makes one (with its live client) and the root layout connects it.
//
// An engine without the route (a build without the `ai` feature) answers 404,
// which reads as `built: false`. A failed fetch keeps the last answer: a
// network blip must not make the panel vanish mid-conversation.

import {NativeApiUnavailableError} from "#ui/api/client.js";
import type {AssistantApi} from "./api";
import type {WireAiStatus, WireProfile} from "./types";

export class AssistantStatus {
    status = $state.raw<WireAiStatus | null>(null);
    /** The last fetch failed (the status shown, if any, is the one before). */
    error = $state<string | null>(null);

    #api: AssistantApi | null = null;
    #epoch = 0;
    /** The app's live client for an engine URL (Ledgeline's is `liveAssistantApi`). */
    readonly #liveApi: ((serverUrl: string) => AssistantApi) | null;

    constructor(liveApi: ((serverUrl: string) => AssistantApi) | null = null) {
        this.#liveApi = liveApi;
    }

    /** True only when the engine says so: the one gate for everything outside Settings. */
    get enabled(): boolean {
        return this.status?.enabled === true;
    }
    get built(): boolean {
        return this.status?.built !== false;
    }
    get profile(): WireProfile | null {
        return this.status?.enabled === true ? this.status.profile : null;
    }
    /** The profiles a chat may be started on, while the assistant is on. */
    get profiles(): WireProfile[] {
        return this.status?.enabled === true ? this.status.profiles : [];
    }
    get api(): AssistantApi | null {
        return this.#api;
    }

    /** Connect to an engine (the layout calls this once per connection) and load. */
    connect(serverUrl: string, api?: AssistantApi): Promise<void> {
        const client = api ?? this.#liveApi?.(serverUrl);
        if (client === undefined) throw new Error("AssistantStatus.connect: no client for this engine (pass one, or a live client to the constructor)");
        this.#api = client;
        this.#epoch += 1;
        this.status = null;
        this.error = null;
        return this.refresh();
    }

    /** Re-read the status: after a Settings change, or a chat that found its settings changed. */
    async refresh(): Promise<void> {
        const api = this.#api;
        if (api === null) return;
        const mine = this.#epoch;
        try {
            const next = await api.status();
            if (mine !== this.#epoch) return;
            this.status = next;
            this.error = null;
        } catch (error) {
            if (mine !== this.#epoch) return;
            if (error instanceof NativeApiUnavailableError) {
                this.status = {built: false, enabled: false, configured: false, disabledForLedger: false, profile: null, profiles: []};
                this.error = null;
            } else {
                this.error = error instanceof Error ? error.message : String(error);
            }
        }
    }

    /** Test-only. */
    reset(): void {
        this.#api = null;
        this.#epoch += 1;
        this.status = null;
        this.error = null;
    }
}
