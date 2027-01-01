import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import FilterNotes from "./FilterNotes.svelte";
import type {FilterOutcome} from "./types";

const outcome = (over: Partial<FilterOutcome>): FilterOutcome => ({
    query: "payee:acme",
    applied: true,
    transactions: 8,
    postings: 8,
    goals: null,
    notes: [],
    ...over,
});

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT FilterNotes", () => {
    it("draws nothing without a filter, or for one with nothing to say", () => {
        const {container, rerender} = render(FilterNotes, {filter: undefined});
        expect(container.textContent).toBe("");
        void rerender({filter: outcome({})});
        expect(container.textContent).toBe("");
    });

    it("says what reads differently, a line each", () => {
        render(FilterNotes, {
            filter: outcome({
                notes: [
                    {kind: "no-holdings", message: "Investments are left out."},
                    {kind: "as-recorded", message: "Shown as recorded."},
                ],
            }),
        });
        expect(screen.getAllByTestId("filter-note").map((note) => note.textContent)).toEqual(["Investments are left out.", "Shown as recorded."]);
    });

    it("says why there are no figures, and clears the filter", async () => {
        await connectFakeEngine({"/api/filter/preview": {transactions: 8, totalTransactions: 403, error: null}});
        await reportFilter.apply("payee:acme");
        render(FilterNotes, {filter: outcome({applied: false, notes: [{kind: "single-transactions", message: "A holding needs all of them."}]})});
        expect(screen.getByTestId("filter-not-applied").textContent).toContain("A holding needs all of them.");
        await fireEvent.click(screen.getByRole("button", {name: "Clear the filter"}));
        expect(reportFilter.applied).toBe("");
    });
});
