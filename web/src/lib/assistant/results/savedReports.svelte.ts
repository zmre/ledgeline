// Saved reports (plan 49 §6.3): a result view kept as its recipe on the
// engine (`ai-recipes.toml` in the config folder), never its numbers. Running
// one asks no model: the engine replays the read tool call and transforms on
// today's books and answers with a dataset, which opens as an ordinary
// results tab, so the table, chart, Table/Chart toggle and export are the
// same ones a chat's result has.
//
// The list itself is the engine's; this store only mirrors it. A run that
// can't go ahead (the books lack the report's accounts, a hand edit the
// engine refuses) keeps its message beside that report.

import type {AssistantApi} from "../api";
import {sentence} from "../transcript";
import type {ViewSpec, WireRecipe} from "../types";
import type {AssistantResults, ResultView} from "./store.svelte";

const message = (error: unknown): string => sentence(error instanceof Error ? error.message : String(error));

/** Run `work`, rejecting with the engine's message as a sentence. */
async function said<T>(work: () => Promise<T>): Promise<T> {
    try {
        return await work();
    } catch (error) {
        throw new Error(message(error), {cause: error});
    }
}

export class SavedReports {
    recipes = $state.raw<WireRecipe[]>([]);
    /** The list has been fetched at least once. */
    loaded = $state(false);
    /** Fetching the list failed. */
    error = $state<string | null>(null);
    /** The report being run, by id. */
    running = $state<string | null>(null);
    /** Why the last run of a report didn't show anything, by its id. */
    runError = $state.raw<{id: string; message: string} | null>(null);

    readonly #getApi: () => AssistantApi | null;
    readonly #results: AssistantResults;

    constructor(getApi: () => AssistantApi | null, results: AssistantResults) {
        this.#getApi = getApi;
        this.#results = results;
    }

    async refresh(): Promise<void> {
        const api = this.#getApi();
        if (api === null) return;
        try {
            this.recipes = (await api.recipes()).recipes;
            this.error = null;
        } catch (error) {
            this.error = message(error);
        }
        this.loaded = true;
    }

    /** Keep `view` shown as `spec` under `name`. Rejects with the engine's sentence. */
    async save(view: ResultView, spec: ViewSpec, name: string): Promise<WireRecipe> {
        const api = this.#getApi();
        if (api === null) throw new Error("The assistant isn't available.");
        const saved = await said(() => api.saveRecipe(view.sessionId, view.datasetId, name.trim(), spec));
        await this.refresh();
        return saved;
    }

    /** Rename report `id`. Rejects with the engine's sentence. */
    async rename(id: string, name: string): Promise<void> {
        const api = this.#getApi();
        if (api === null) return;
        this.recipes = (await said(() => api.renameRecipe(id, name.trim()))).recipes;
    }

    /** Delete report `id`. Rejects with the engine's sentence. */
    async remove(id: string): Promise<void> {
        const api = this.#getApi();
        if (api === null) return;
        this.recipes = (await said(() => api.deleteRecipe(id))).recipes;
        if (this.runError?.id === id) this.runError = null;
    }

    /** Run report `id` on today's books and show it in a new results tab. Resolves to that tab, or `null` (the reason in `runError`). */
    async run(id: string): Promise<ResultView | null> {
        const api = this.#getApi();
        if (api === null || this.running !== null) return null;
        this.running = id;
        this.runError = null;
        try {
            const ran = await api.runRecipe(id);
            const view: ResultView = {
                key: `report-${ran.session}-${ran.view.dataset}`,
                sessionId: ran.session,
                datasetId: ran.view.dataset,
                title: ran.view.title,
                spec: ran.view.spec,
            };
            this.#results.open(view);
            return view;
        } catch (error) {
            this.runError = {id, message: message(error)};
            return null;
        } finally {
            this.running = null;
        }
    }
}
