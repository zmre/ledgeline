// What the journal table says when it has no rows to show: nothing matched
// (and, under a date range, a one-click widening to all time), or the engine
// refused the request (a search it can't read), which no Retry will change.
//
// A separate file because module-level runes state (the filter and journal
// view stores) is shared per FILE.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {showRows, VIEW_GENERATION} from "#lib/testing/journalViewFixture.js";
import {filters} from "#lib/stores/filters.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import TransactionTable from "./TransactionTable.svelte";

/** jsdom has no ResizeObserver, and the accounts column header registers one. */
class FakeResizeObserver {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
}

beforeEach(() => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
});

afterEach(() => {
    vi.unstubAllGlobals();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    filters.reset();
});

describe("COMPONENT TransactionTable with nothing to show", () => {
    it("offers all time when a date range left nothing, and widens only the dates", async () => {
        filters.setRange("2026-07-01", "2026-07-31");
        filters.setQuery("amt:>200");
        await showRows([]);
        render(TransactionTable);

        expect(await screen.findByText("No transactions match in this date range.")).toBeTruthy();
        await fireEvent.click(screen.getByRole("button", {name: "Search all time"}));

        expect(filters.value.from).toBeNull();
        expect(filters.value.to).toBeNull();
        expect(filters.value.preset).toBe("all");
        expect(filters.value.query).toBe("amt:>200");
    });

    it("offers nothing more over all time", async () => {
        filters.applyPreset("all");
        await showRows([]);
        render(TransactionTable);

        expect(await screen.findByText("No transactions match the current filters.")).toBeTruthy();
        expect(screen.queryByRole("button", {name: "Search all time"})).toBeNull();
    });

    it("shows a refused search's reason with no Retry", async () => {
        const why = "can't search for `amt:>lots`: `amt:>lots` is not an amount this engine reads";
        vi.stubGlobal("fetch", () => Promise.resolve(new Response(why, {status: 400})));
        resetJournalView();
        journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: "amt:>lots"}, null);
        render(TransactionTable);

        const alert = await screen.findByTestId("journal-rows-error");
        expect(alert.textContent).toContain("Ledgeline can't show these transactions.");
        expect(alert.textContent).toContain(why);
        expect(screen.queryByRole("button", {name: "Retry"})).toBeNull();
    });

    it("keeps Retry for a failure that asking again may fix", async () => {
        vi.stubGlobal("fetch", () => Promise.resolve(new Response("", {status: 503})));
        resetJournalView();
        journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""}, null);
        render(TransactionTable);

        const alert = await screen.findByTestId("journal-rows-error");
        expect(alert.textContent).toContain("Couldn't load these transactions.");
        expect(screen.getByRole("button", {name: "Retry"})).toBeTruthy();
    });
});
