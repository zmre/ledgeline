// The results pane (plan 49 §6.2): tabs from the model's views, datasets
// fetched a page at a time, a gone dataset said plainly, and the table and
// chart views over them.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {NotFoundError} from "#ui/api/client.js";
import type {AssistantApi} from "../api";
import {AssistantChat} from "../chatStore.svelte";
import {localProfile} from "../fixtures";
import {pendingApi} from "../testApi";
import type {WireDataset} from "../types";
import {PIE_TOO_MANY} from "./data";
import {amount, dataset} from "./fixtures";
import ChartProbe from "#ui/testing/fixtures/ChartProbe.svelte";
import ResultsPane from "./ResultsPane.svelte";

/** What the app supplies: its chart, and an .xlsx exporter (Export only shows with one). */
const host = {chart: ChartProbe, exportWorkbook: async () => {}};
import {AssistantResults, DATASET_GONE, type ResultView} from "./store.svelte";

function api(answer: (offset: number, limit: number) => Promise<WireDataset>): AssistantApi & {dataset: ReturnType<typeof vi.fn>} {
    const never = () => new Promise<never>(() => {});
    return {
        ...pendingApi(),
        status: never,
        config: never,
        putProfile: never,
        deleteProfile: never,
        putKey: never,
        deleteKey: never,
        check: never,
        setDefault: never,
        openSession: never,
        send: never,
        events: never,
        cancel: never,
        close: async () => {},
        dataset: vi.fn((_s: string, _d: string, offset: number, limit: number) => answer(offset, limit)),
    };
}

const view = (overrides: Partial<ResultView> = {}): ResultView => ({
    key: "s1-5",
    sessionId: "s1",
    datasetId: "d3",
    title: "Spending",
    spec: {kind: "table"},
    ...overrides,
});

/** A dataset of `total` rows served in pages. */
function paged(total: number) {
    const rows = Array.from({length: total}, (_, i) => [`p${i}`, null, amount(`$${i}`, ["$", BigInt(i * 100), 2]), i]);
    return async (offset: number, limit: number) => dataset({total, offset, rows: rows.slice(offset, offset + limit)});
}

describe("UNIT AssistantResults", () => {
    it("opens each view once, selects the newest, and closes to a neighbour", () => {
        const results = new AssistantResults(() => null);
        results.open(view({key: "a"}));
        results.open(view({key: "b"}));
        results.open(view({key: "a"}));
        expect(results.views.map((v) => v.key)).toEqual(["a", "b"]);
        expect(results.current?.key).toBe("a");
        results.close("a");
        expect(results.current?.key).toBe("b");
        results.clear();
        expect(results.views).toEqual([]);
    });

    it("loads the first page once, then more on request, then everything for an export", async () => {
        const fake = api(paged(1_200));
        const results = new AssistantResults(() => fake);
        const v = view();
        await results.load(v);
        await results.load(v);
        expect(fake.dataset).toHaveBeenCalledTimes(1);
        expect(fake.dataset).toHaveBeenCalledWith("s1", "d3", 0, 500);
        await results.loadMore(v);
        expect(fake.dataset).toHaveBeenLastCalledWith("s1", "d3", 500, 500);
        const all = await results.all(v);
        expect(fake.dataset).toHaveBeenLastCalledWith("s1", "d3", 1_000, 5_000);
        expect(all.rows).toHaveLength(1_200);
        expect(all.rows[1_199][0]).toBe("p1199");
    });

    it("says a dataset the engine no longer keeps is gone", async () => {
        const results = new AssistantResults(() => api(() => Promise.reject(new NotFoundError("no such dataset in this conversation"))));
        await results.load(view());
        expect(results.stateOf(view())).toEqual({status: "gone", message: DATASET_GONE});
        await expect(results.all(view())).rejects.toThrow(DATASET_GONE);
    });

    it("opens a tab for each view the model asks for", async () => {
        const polls = [
            {
                events: [
                    {seq: 1, type: "dataset" as const, id: "d3", title: "Spending", rows: 3},
                    {seq: 2, type: "view" as const, dataset: "d3", title: "Spending", spec: {kind: "table" as const}},
                    {seq: 3, type: "turnEnd" as const, reason: "done" as const},
                ],
                next: 3,
                busy: false,
            },
        ];
        const fake: AssistantApi = {
            ...api(paged(3)),
            openSession: async () => ({id: "s1", profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: null}, promptVersion: 1}),
            send: async () => 1,
            events: async () => polls.shift() ?? new Promise<never>(() => {}),
        };
        const chat = new AssistantChat(() => fake);
        await chat.send("show me");
        await vi.waitFor(() => expect(chat.results.views).toHaveLength(1));
        expect(chat.results.views[0]).toEqual({key: "s1-2", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}});
        chat.newChat();
        expect(chat.results.views).toEqual([]);
    });
});

describe("COMPONENT ResultsPane", () => {
    it("shows a table with the journal's formatting, sortable, with provenance and Copy command", async () => {
        const results = new AssistantResults(() => api(paged(3)));
        results.open(view());
        render(ResultsPane, {results, ...host});
        const table = await screen.findByTestId("dataset-table");
        const firstColumn = () => [...table.querySelectorAll("tbody tr")].map((tr) => tr.querySelector("td")?.textContent);
        expect(firstColumn()).toEqual(["p0", "p1", "p2"]);
        expect(table.querySelector("tbody tr td:nth-child(3)")?.textContent).toBe("$0");
        expect(table.querySelector("tbody tr td:nth-child(3)")?.className).toContain("text-right");
        await fireEvent.click(within(table).getAllByTestId("dataset-sort")[2]);
        expect(firstColumn()).toEqual(["p2", "p1", "p0"]);
        const footer = screen.getByTestId("result-provenance");
        expect(footer.textContent).toContain("From hledger register liabilities:card -O json → group by payee → top 10.");
        const writeText = vi.fn(async () => {});
        Object.assign(navigator, {clipboard: {writeText}});
        await fireEvent.click(within(footer).getByTestId("result-copy-command"));
        expect(writeText).toHaveBeenCalledWith("hledger register liabilities:card");
        expect(screen.getByRole("button", {name: "Export this result as xlsx"})).toBeTruthy();
    });

    it("offers more rows past the first page", async () => {
        const fake = api(paged(700));
        const results = new AssistantResults(() => fake);
        results.open(view());
        render(ResultsPane, {results, ...host});
        const more = await screen.findByTestId("dataset-more");
        expect(more.textContent).toContain("Showing 500 of 700 rows");
        await fireEvent.click(within(more).getByRole("button"));
        await vi.waitFor(() => expect(screen.queryByTestId("dataset-more")).toBeNull());
        expect(screen.getByTestId("dataset-table").querySelectorAll("tbody tr")).toHaveLength(700);
    });

    it("says a pie has too many slices instead of drawing one", async () => {
        const results = new AssistantResults(() => api(paged(9)));
        results.open(view({spec: {kind: "pie", x: "payee", y: ["total"]}}));
        render(ResultsPane, {results, ...host});
        expect((await screen.findByTestId("result-chart-refused")).textContent).toBe(PIE_TOO_MANY);
        expect(screen.queryByTestId("result-png")).toBeNull();
    });

    it("draws a chart with its image downloads", async () => {
        const results = new AssistantResults(() => api(paged(4)));
        results.open(view({spec: {kind: "bar", x: "payee", y: ["total"]}}));
        render(ResultsPane, {results, ...host});
        expect((await screen.findByTestId("dataset-chart")).getAttribute("data-kind")).toBe("bar");
        expect(screen.getByTestId("result-png")).toBeTruthy();
        expect(screen.getByTestId("result-svg")).toBeTruthy();
    });

    it("says when a dataset is gone", async () => {
        const results = new AssistantResults(() => api(() => Promise.reject(new NotFoundError("gone"))));
        results.open(view());
        render(ResultsPane, {results, ...host});
        expect((await screen.findByTestId("result-unavailable")).textContent?.trim()).toBe(DATASET_GONE);
    });

    it("switches and closes tabs", async () => {
        const results = new AssistantResults(() => api(paged(2)));
        results.open(view({key: "a", title: "First"}));
        results.open(view({key: "b", title: "Second"}));
        render(ResultsPane, {results, ...host});
        const tabs = screen.getAllByTestId("result-tab");
        expect(tabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["false", "true"]);
        await fireEvent.click(tabs[0]);
        expect(screen.getAllByTestId("result-tab")[0].getAttribute("aria-selected")).toBe("true");
        await fireEvent.click(screen.getByRole("button", {name: "Close First"}));
        expect(screen.getAllByTestId("result-tab").map((t) => t.textContent?.trim())).toEqual(["Second"]);
    });

    describe("charting a table yourself", () => {
        async function charted() {
            const results = new AssistantResults(() => api(paged(4)));
            results.open(view());
            render(ResultsPane, {results, ...host});
            await screen.findByTestId("dataset-table");
            await fireEvent.click(screen.getByTestId("result-show-chart"));
        }

        it("charts with sensible defaults, focused on the kind, with image downloads", async () => {
            await charted();
            const kind = screen.getByTestId("result-chart-kind") as HTMLSelectElement;
            await vi.waitFor(() => expect(document.activeElement).toBe(kind));
            expect(kind.value).toBe("bar");
            expect((screen.getByTestId("result-chart-x") as HTMLSelectElement).value).toBe("payee");
            const values = screen.getAllByTestId("result-chart-value") as HTMLInputElement[];
            expect(values.map((v) => [v.parentElement?.textContent?.trim(), v.checked])).toEqual([
                ["date", false],
                ["total", true],
                ["count", true],
            ]);
            expect(screen.getByTestId("dataset-chart").getAttribute("data-kind")).toBe("bar");
            expect(screen.queryByTestId("dataset-table")).toBeNull();
            expect(screen.getByTestId("result-png")).toBeTruthy();
            expect(screen.getByTestId("result-svg")).toBeTruthy();
            expect(screen.getByRole("button", {name: "Export this result as xlsx"})).toBeTruthy();
        });

        it("changes kind and values, and shows chartData's refusal the same way", async () => {
            await charted();
            await fireEvent.change(screen.getByTestId("result-chart-kind"), {target: {value: "line"}});
            expect(screen.getByTestId("dataset-chart").getAttribute("data-kind")).toBe("line");
            const values = () => screen.getAllByTestId("result-chart-value") as HTMLInputElement[];
            await fireEvent.click(values()[0]);
            expect(screen.getByTestId("result-chart-refused").textContent).toBe("\"date\" isn't a number column, so it can't be charted.");
            expect(screen.queryByTestId("result-png")).toBeNull();
            await fireEvent.click(values()[0]);
            await fireEvent.change(screen.getByTestId("result-chart-kind"), {target: {value: "pie"}});
            expect(values().map((v) => v.checked)).toEqual([false, true, false]);
            expect(screen.getByTestId("dataset-chart").getAttribute("data-kind")).toBe("pie");
        });

        it("goes back to the table, and keeps the choice for next time", async () => {
            await charted();
            await fireEvent.change(screen.getByTestId("result-chart-kind"), {target: {value: "area"}});
            await fireEvent.click(screen.getByTestId("result-show-table"));
            expect(screen.getByTestId("dataset-table")).toBeTruthy();
            expect(screen.queryByTestId("result-chart-controls")).toBeNull();
            expect(screen.getByTestId("result-show-table").getAttribute("aria-pressed")).toBe("true");
            await fireEvent.click(screen.getByTestId("result-show-chart"));
            expect((screen.getByTestId("result-chart-kind") as HTMLSelectElement).value).toBe("area");
        });

        it("isn't offered on the model's own charts", async () => {
            const results = new AssistantResults(() => api(paged(4)));
            results.open(view({spec: {kind: "bar", x: "payee", y: ["total"]}}));
            render(ResultsPane, {results, ...host});
            await screen.findByTestId("dataset-chart");
            expect(screen.queryByTestId("result-show-chart")).toBeNull();
        });
    });
});
