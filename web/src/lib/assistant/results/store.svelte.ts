// The results pane's state (plan 49 §6.2): one tab per view the model asked
// for (or per dataset the user chose to Show), and the datasets' rows, fetched
// from the engine a page at a time. Memory only, like the chat it belongs to
// (A4): New chat clears it, nothing is saved.
//
// A dataset belongs to the session that made it, so a view remembers its
// session; the engine keeps a session's last 64 datasets and a 404 says that
// one has gone.

import {NotFoundError} from "#lib/api/native.js";
import type {AssistantApi} from "../api";
import {sentence} from "../transcript";
import type {ViewSpec, WireDataset} from "../types";
import {answerTableDataset} from "./answerTable";

/** Rows fetched per page for the table. */
export const PAGE_ROWS = 500;
/** Rows fetched per page when loading everything for an export (the engine's cap). */
export const EXPORT_PAGE_ROWS = 5_000;

/** Said for a dataset the engine no longer keeps. */
export const DATASET_GONE = "This result is no longer kept: a conversation keeps its last 64. Ask again to rebuild it.";

/** The session of results made in the browser from a table in an answer: never fetched. */
export const ANSWER_SESSION = "answer";

/** One results tab. */
export interface ResultView {
    /** Stable tab key: the `view` event's transcript key, or `table-<session>-<dataset>` for a Show. */
    key: string;
    sessionId: string;
    datasetId: string;
    title: string;
    spec: ViewSpec;
}

export type DatasetState =
    {status: "loading"} | {status: "ready"; data: WireDataset; loadingMore: boolean} | {status: "gone"; message: string} | {status: "error"; message: string};

const datasetKey = (sessionId: string, datasetId: string): string => `${sessionId}/${datasetId}`;

export class AssistantResults {
    views = $state.raw<ResultView[]>([]);
    /** The tab showing, by key. */
    selected = $state<string | null>(null);
    /** Datasets by `session/dataset`. */
    datasets = $state.raw<Record<string, DatasetState>>({});

    readonly #getApi: () => AssistantApi | null;
    #epoch = 0;
    #answerTables = 0;

    constructor(getApi: () => AssistantApi | null) {
        this.#getApi = getApi;
    }

    get current(): ResultView | null {
        return this.views.find((view) => view.key === this.selected) ?? this.views.at(-1) ?? null;
    }

    /** Add a tab (once per key) and show it. */
    open(view: ResultView): void {
        if (!this.views.some((v) => v.key === view.key)) this.views = [...this.views, view];
        this.selected = view.key;
    }

    /** Show a dataset as a table (the transcript's Show). */
    openTable(sessionId: string, datasetId: string, title: string): ResultView {
        const view: ResultView = {key: `table-${sessionId}-${datasetId}`, sessionId, datasetId, title, spec: {kind: "table"}};
        this.open(view);
        return view;
    }

    /** Show a table the model typed in its answer (the answer's "Open in results"): kept here, every row loaded. */
    openAnswerTable(title: string, header: readonly string[], rows: readonly (readonly string[])[]): ResultView {
        this.#answerTables += 1;
        const datasetId = `t${this.#answerTables}`;
        this.#set(datasetKey(ANSWER_SESSION, datasetId), {status: "ready", data: answerTableDataset(datasetId, title, header, rows), loadingMore: false});
        const view: ResultView = {key: `answer-${datasetId}`, sessionId: ANSWER_SESSION, datasetId, title, spec: {kind: "table"}};
        this.open(view);
        return view;
    }

    select(key: string): void {
        if (this.views.some((v) => v.key === key)) this.selected = key;
    }

    close(key: string): void {
        const at = this.views.findIndex((v) => v.key === key);
        if (at === -1) return;
        this.views = this.views.filter((v) => v.key !== key);
        if (this.selected === key) this.selected = this.views[Math.min(at, this.views.length - 1)]?.key ?? null;
    }

    stateOf(view: ResultView): DatasetState | null {
        return this.datasets[datasetKey(view.sessionId, view.datasetId)] ?? null;
    }

    #set(key: string, state: DatasetState): void {
        this.datasets = {...this.datasets, [key]: state};
    }

    #failure(error: unknown): DatasetState {
        if (error instanceof NotFoundError) return {status: "gone", message: DATASET_GONE};
        return {status: "error", message: sentence(error instanceof Error ? error.message : String(error))};
    }

    /** Fetch the first page of a view's dataset, unless it is loaded or loading. */
    async load(view: ResultView, retry = false): Promise<void> {
        const key = datasetKey(view.sessionId, view.datasetId);
        const known = this.datasets[key];
        if (known !== undefined && !(retry && known.status === "error")) return;
        const api = this.#getApi();
        if (api === null) return;
        const epoch = this.#epoch;
        this.#set(key, {status: "loading"});
        try {
            const data = await api.dataset(view.sessionId, view.datasetId, 0, PAGE_ROWS);
            if (epoch === this.#epoch) this.#set(key, {status: "ready", data, loadingMore: false});
        } catch (error) {
            if (epoch === this.#epoch) this.#set(key, this.#failure(error));
        }
    }

    /** Fetch the next page (or, with `all`, every remaining row) after what is loaded. Resolves to the dataset as loaded. */
    async loadMore(view: ResultView, all = false): Promise<WireDataset | null> {
        const key = datasetKey(view.sessionId, view.datasetId);
        const api = this.#getApi();
        let state = this.datasets[key];
        if (api === null || state === undefined || state.status !== "ready") return null;
        const epoch = this.#epoch;
        this.#set(key, {...state, loadingMore: true});
        try {
            let data = state.data;
            do {
                const page = await api.dataset(view.sessionId, view.datasetId, data.rows.length, all ? EXPORT_PAGE_ROWS : PAGE_ROWS);
                if (epoch !== this.#epoch) return null;
                data = {...page, offset: 0, rows: [...data.rows, ...page.rows]};
                if (page.rows.length === 0) break;
            } while (all && data.rows.length < data.total);
            state = {status: "ready", data, loadingMore: false};
            this.#set(key, state);
            return data;
        } catch (error) {
            if (epoch === this.#epoch) this.#set(key, this.#failure(error));
            throw error;
        }
    }

    /** Every row of a view's dataset, fetching what isn't loaded yet (for an export). */
    async all(view: ResultView): Promise<WireDataset> {
        await this.load(view);
        const state = this.stateOf(view);
        if (state === null || state.status !== "ready")
            throw new Error(state !== null && "message" in state ? state.message : "The result couldn't be loaded.");
        if (state.data.rows.length >= state.data.total) return state.data;
        const data = await this.loadMore(view, true);
        if (data === null) throw new Error("The result couldn't be loaded.");
        return data;
    }

    /** Forget everything (New chat). */
    clear(): void {
        this.#epoch += 1;
        this.views = [];
        this.selected = null;
        this.datasets = {};
    }
}
