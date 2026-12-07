// Saved reports (plan 49 §6.3): decoding the engine's list, saving a view's
// recipe as it is showing, running one into an ordinary results tab, and the
// list's run/rename/delete with the engine's refusals shown beside the report.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {ConflictError} from "#ui/api/client.js";
import type {AssistantApi} from "../api";
import {decodeRecipeRun, decodeRecipes} from "../decode";
import {pendingApi} from "../testApi";
import type {WireRecipe, WireRecipeRun, WireRecipes} from "../types";
import {dataset} from "./fixtures";
import ChartProbe from "#ui/testing/fixtures/ChartProbe.svelte";
import ResultsPane from "./ResultsPane.svelte";

/** What the app supplies: its chart, and an .xlsx exporter (Export only shows with one). */
const host = {chart: ChartProbe, exportWorkbook: async () => {}};
import {SavedReports} from "./savedReports.svelte";
import SavedReportsList from "./SavedReportsList.svelte";
import {AssistantResults, type ResultView} from "./store.svelte";

const recipe = (overrides: Partial<WireRecipe> = {}): WireRecipe => ({
    id: "r20261127T101500-ab12cd34",
    name: "Food by month",
    title: "Food by month",
    ledger: "/books/main.journal",
    thisLedger: true,
    created: "2026-11-27T10:15:00-05:00",
    view: {kind: "bar", x: "account", y: ["total"]},
    steps: ["hledger balance expenses:food -p thisyear -M", "sort by total descending"],
    problem: null,
    ...overrides,
});

const ran: WireRecipeRun = {
    id: "r20261127T101500-ab12cd34",
    name: "Food by month",
    session: "f".repeat(32),
    datasets: ["d1", "d2"],
    view: {dataset: "d2", title: "Food by month", spec: {kind: "bar", x: "account", y: ["total"]}},
};

const listOf = (...recipes: WireRecipe[]): WireRecipes => ({recipes, max: 200});

function fakeApi(overrides: Partial<AssistantApi> = {}): AssistantApi {
    return {...pendingApi(), dataset: async () => dataset(), ...overrides};
}

describe("UNIT saved reports decoding", () => {
    it("decodes the list, keeping a hand-edited entry with a view this build can't draw", () => {
        const decoded = decodeRecipes({
            recipes: [
                {...recipe(), view: {kind: "bar", x: "account", y: ["total"]}},
                {
                    id: "r20261127T101500-00000001",
                    name: "x",
                    title: "x",
                    ledger: "elsewhere",
                    thisLedger: false,
                    created: "",
                    view: {kind: "html"},
                    steps: [],
                    problem: '"html" isn\'t a table or chart kind',
                },
                {id: null, name: "(unreadable)", title: "", ledger: "", thisLedger: false, created: "", view: null, steps: [], problem: "it can't be read"},
            ],
            max: 200,
        });
        expect(decoded.recipes[0]).toEqual(recipe());
        expect(decoded.recipes[1].view).toBeNull();
        expect(decoded.recipes[2].id).toBeNull();
        expect(() => decodeRecipes({recipes: [{...recipe(), thisLedger: "yes"}], max: 1})).toThrow(/thisLedger/);
    });

    it("decodes a run", () => {
        expect(decodeRecipeRun({...ran, view: {...ran.view, spec: {kind: "bar", x: "account", y: ["total"]}}})).toEqual(ran);
        expect(() => decodeRecipeRun({...ran, view: {dataset: "d2", title: "t", spec: {kind: "bar", x: "a", y: []}}})).toThrow();
    });
});

describe("UNIT SavedReports", () => {
    it("runs a report into a results tab", async () => {
        const runRecipe = vi.fn(async () => ran);
        const results = new AssistantResults(() => null);
        const reports = new SavedReports(() => fakeApi({runRecipe}), results);
        const view = await reports.run(ran.id);
        expect(runRecipe).toHaveBeenCalledWith(ran.id);
        expect(view).toEqual({key: `report-${ran.session}-d2`, sessionId: ran.session, datasetId: "d2", title: "Food by month", spec: ran.view.spec});
        expect(results.current?.key).toBe(view?.key);
        expect(reports.running).toBeNull();
    });

    it("keeps why a run couldn't go ahead beside that report", async () => {
        const refusal = 'These books have no account matching "expenses:travel", so this report would be empty. It was made on other books.';
        const results = new AssistantResults(() => null);
        const reports = new SavedReports(() => fakeApi({runRecipe: () => Promise.reject(new ConflictError(refusal))}), results);
        expect(await reports.run("r1")).toBeNull();
        expect(reports.runError).toEqual({id: "r1", message: refusal});
        expect(results.views).toEqual([]);
    });

    it("saves the spec it is given, then refreshes the list; a refusal rejects as a sentence", async () => {
        const saveRecipe = vi.fn(async () => recipe());
        const recipes = vi.fn(async () => listOf(recipe()));
        const reports = new SavedReports(() => fakeApi({saveRecipe, recipes}), new AssistantResults(() => null));
        const view: ResultView = {key: "k", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}};
        await reports.save(view, {kind: "line", x: "date", y: ["total"]}, "  Spending  ");
        expect(saveRecipe).toHaveBeenCalledWith("s1", "d3", "Spending", {kind: "line", x: "date", y: ["total"]});
        expect(reports.recipes).toEqual([recipe()]);

        const refusing = new SavedReports(
            () => fakeApi({saveRecipe: () => Promise.reject(new Error("no such result in this conversation"))}),
            new AssistantResults(() => null)
        );
        await expect(refusing.save(view, {kind: "table"}, "x")).rejects.toThrow("No such result in this conversation.");
    });
});

describe("COMPONENT Save as report", () => {
    it("names the view and saves it as it is showing, the user's own chart included", async () => {
        const saveRecipe = vi.fn(async () => recipe());
        const fake = fakeApi({saveRecipe, recipes: async () => listOf(recipe())});
        const results = new AssistantResults(() => fake);
        const reports = new SavedReports(() => fake, results);
        results.open({key: "k", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}});
        render(ResultsPane, {results, reports, ...host});
        await screen.findByTestId("dataset-table");
        await fireEvent.click(screen.getByTestId("result-show-chart"));
        await fireEvent.click(screen.getByTestId("result-save"));
        const name = screen.getByTestId("result-save-name") as HTMLInputElement;
        expect(name.value).toBe("Spending");
        await fireEvent.input(name, {target: {value: "Card by payee"}});
        await fireEvent.click(screen.getByTestId("result-save-confirm"));
        await vi.waitFor(() => expect(screen.getByTestId("result-saved").textContent).toContain("Card by payee"));
        expect(saveRecipe).toHaveBeenCalledWith("s1", "d3", "Card by payee", {kind: "bar", x: "payee", y: ["total", "count"]});
        expect(screen.queryByTestId("result-save-form")).toBeNull();
    });

    it("shows the engine's refusal, and Escape closes the form", async () => {
        const fake = fakeApi({saveRecipe: () => Promise.reject(new Error("this result can't be saved as a report: it can't be remade"))});
        const results = new AssistantResults(() => fake);
        results.open({key: "k", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}});
        render(ResultsPane, {results, reports: new SavedReports(() => fake, results), ...host});
        await screen.findByTestId("dataset-table");
        await fireEvent.click(screen.getByTestId("result-save"));
        await fireEvent.click(screen.getByTestId("result-save-confirm"));
        expect((await screen.findByTestId("result-save-error")).textContent).toBe("This result can't be saved as a report: it can't be remade.");
        await fireEvent.keyDown(screen.getByTestId("result-save-name"), {key: "Escape"});
        expect(screen.queryByTestId("result-save-form")).toBeNull();
    });

    it("isn't offered without saved reports", async () => {
        const results = new AssistantResults(() => fakeApi());
        results.open({key: "k", sessionId: "s1", datasetId: "d3", title: "Spending", spec: {kind: "table"}});
        render(ResultsPane, {results, ...host});
        await screen.findByTestId("dataset-table");
        expect(screen.queryByTestId("result-save")).toBeNull();
    });
});

describe("COMPONENT SavedReportsList", () => {
    async function listed(overrides: Partial<AssistantApi>, ...recipes: WireRecipe[]) {
        const results = new AssistantResults(() => null);
        const reports = new SavedReports(() => fakeApi({recipes: async () => listOf(...recipes), ...overrides}), results);
        await reports.refresh();
        render(SavedReportsList, {reports});
        return {reports, results};
    }

    it("lists reports with how each is made, and says when there are none", async () => {
        await listed({}, recipe(), recipe({id: "r20261127T101500-00000002", name: "Elsewhere", thisLedger: false}));
        const items = screen.getAllByTestId("saved-report");
        expect(items.map((item) => within(item).getByTestId("saved-report-name").textContent)).toEqual(["Food by month", "Elsewhere"]);
        expect(items[0].textContent).toContain("hledger balance expenses:food -p thisyear -M → sort by total descending");
        expect(items[0].textContent).toContain("Bar chart");
        expect(within(items[1]).getByText("Other books")).toBeTruthy();
    });

    it("says there are none yet", async () => {
        await listed({});
        expect(screen.getByTestId("saved-reports-empty")).toBeTruthy();
    });

    it("runs one, and shows a missing-accounts refusal under it", async () => {
        const refusal = 'These books have no account matching "expenses:food", so this report would be empty. It was made on other books.';
        const runRecipe = vi.fn((): Promise<WireRecipeRun> => Promise.reject(new ConflictError(refusal)));
        await listed({runRecipe}, recipe());
        await fireEvent.click(screen.getByRole("button", {name: "Run Food by month"}));
        expect((await screen.findByTestId("saved-report-error")).textContent).toBe(refusal);
    });

    it("won't run a report the engine refuses, and says why", async () => {
        await listed({}, recipe({problem: '"read_file" isn\'t a tool a saved report may use'}));
        expect((screen.getByTestId("saved-report-run") as HTMLButtonElement).disabled).toBe(true);
        expect(screen.getByTestId("saved-report-problem").textContent).toContain("read_file");
    });

    it("renames with Enter, and Escape cancels", async () => {
        const renameRecipe = vi.fn(async (_id: string, name: string) => listOf(recipe({name})));
        await listed({renameRecipe}, recipe());
        await fireEvent.click(screen.getByTestId("saved-report-rename"));
        const input = screen.getByTestId("saved-report-name-input") as HTMLInputElement;
        await vi.waitFor(() => expect(document.activeElement).toBe(input));
        await fireEvent.keyDown(input, {key: "Escape"});
        expect(screen.queryByTestId("saved-report-name-input")).toBeNull();

        await fireEvent.click(screen.getByTestId("saved-report-rename"));
        await fireEvent.input(screen.getByTestId("saved-report-name-input"), {target: {value: "Groceries"}});
        await fireEvent.submit(screen.getByTestId("saved-report-name-input").closest("form") as HTMLFormElement);
        await vi.waitFor(() => expect(screen.getByTestId("saved-report-name").textContent).toBe("Groceries"));
        expect(renameRecipe).toHaveBeenCalledWith(recipe().id, "Groceries");
    });

    it("deletes on the second press only", async () => {
        const deleteRecipe = vi.fn(async () => listOf());
        await listed({deleteRecipe}, recipe());
        const remove = screen.getByTestId("saved-report-delete");
        await fireEvent.click(remove);
        expect(deleteRecipe).not.toHaveBeenCalled();
        expect(remove.textContent).toBe("Delete?");
        await fireEvent.click(remove);
        await vi.waitFor(() => expect(screen.queryByTestId("saved-report")).toBeNull());
        expect(deleteRecipe).toHaveBeenCalledWith(recipe().id);
    });
});
