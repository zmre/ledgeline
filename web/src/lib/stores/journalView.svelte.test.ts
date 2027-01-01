// The journal VIEW store: the filtered journal fetched a block at a time. What
// matters is which requests it makes and what it keeps — the table renders
// whatever `rowAt` answers, so a block fetched twice, kept too long, or dropped
// on an edit is visible to the user as wasted time, memory, or a flash of
// skeleton rows.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {Transaction} from "#lib/domain/types.js";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {summaryBody, wireRow} from "#lib/testing/journalViewFixture.js";
import {BLOCK_SIZE, journalView, resetJournalView} from "./journalView.svelte";

const txn = (index: number, description = `txn ${index}`): Transaction => ({
    index,
    date: "2026-01-01",
    status: "unmarked",
    description,
    code: "",
    comment: "",
    tags: [],
    postings: [],
});

const ALL = {from: null, to: null, accounts: new Set<string>(), query: ""};

/** A fake engine over `count` rows, tagging each row's description with the generation it was served at. */
function serve(count: number): {calls: URL[]; generation: {value: string}; register: {value: string | undefined}} {
    const calls: URL[] = [];
    const generation = {value: "g1"};
    const register: {value: string | undefined} = {value: undefined};
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        const url = new URL(String(input));
        calls.push(url);
        if (url.pathname.endsWith("/api/journal/summary"))
            return Promise.resolve(new Response(JSON.stringify(summaryBody(count, {generation: generation.value}))));
        if (url.pathname.endsWith("/api/journal/rows")) {
            const offset = Number(url.searchParams.get("offset"));
            const limit = Number(url.searchParams.get("limit"));
            const asc = url.searchParams.get("order") === "asc";
            const rows = Array.from({length: Math.max(0, Math.min(limit, count - offset))}, (_, i) => {
                const position = offset + i;
                const index = asc ? position + 1 : count - position;
                return wireRow(txn(index, `${generation.value}:${index}`));
            });
            return Promise.resolve(new Response(JSON.stringify({generation: generation.value, total: count, offset, rows, registerOf: register.value})));
        }
        return Promise.resolve(new Response("no route", {status: 404}));
    });
    return {calls, generation, register};
}

const rowsCalls = (calls: URL[]): number[] =>
    calls.filter((url) => url.pathname.endsWith("/rows")).map((url) => Number(url.searchParams.get("offset")) / BLOCK_SIZE);

beforeEach(() => resetJournalView());
afterEach(() => vi.unstubAllGlobals());

describe("UNIT journalView", () => {
    it("loads the summary and the first block on sync, and nothing more until asked", async () => {
        const {calls} = serve(1000);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        expect(journalView.total).toBe(1000);
        expect(journalView.summary?.total).toBe(1000);
        expect(journalView.rowAt(0)?.txn.index).toBe(1000);
        expect(journalView.rowAt(BLOCK_SIZE)).toBeNull();
        expect(rowsCalls(calls)).toEqual([0]);
        // Re-syncing to the same question is free.
        journalView.sync(FAKE_ENGINE, "g1", {...ALL, accounts: new Set<string>()});
        expect(calls).toHaveLength(2);
    });

    it("fetches the blocks a window touches plus one either side, once each", async () => {
        const {calls} = serve(2000);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        journalView.ensure(450, 480);
        journalView.ensure(450, 480);
        await vi.waitFor(() => expect(journalView.rowAt(3 * BLOCK_SIZE)).not.toBeNull());
        expect(rowsCalls(calls).sort()).toEqual([0, 1, 2, 3]);
        expect(journalView.rowAt(460)?.txn.index).toBe(2000 - 460);
    });

    it("never asks past the end of the view", async () => {
        const {calls} = serve(250);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.total).toBe(250));
        journalView.ensure(200, 250);
        await vi.waitFor(() => expect(journalView.rowAt(249)).not.toBeNull());
        expect(Math.max(...rowsCalls(calls))).toBe(1);
    });

    it("keeps the old rows on screen across a generation change until fresh ones arrive", async () => {
        const {generation} = serve(500);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        generation.value = "g2";
        journalView.sync(FAKE_ENGINE, "g2", ALL);
        // Still the g1 copy — no skeleton flash after an edit.
        expect(journalView.rowAt(0)?.txn.description).toBe("g1:500");
        journalView.ensure(0, 20);
        await vi.waitFor(() => expect(journalView.rowAt(0)?.txn.description).toBe("g2:500"));
    });

    it("drops everything on a filter change: a different list", async () => {
        serve(500);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        journalView.sync(FAKE_ENGINE, "g1", {...ALL, query: "rent"});
        expect(journalView.rowAt(0)).toBeNull();
        expect(journalView.total).toBeNull();
        expect(journalView.summary).toBeNull();
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
    });

    it("knows the account the rows are a register of, until the list is another", async () => {
        const {register} = serve(500);
        register.value = "assets:checking";
        journalView.sync(FAKE_ENGINE, "g1", {...ALL, accounts: new Set(["assets:checking"])});
        expect(journalView.registerOf).toBeNull();
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        expect(journalView.registerOf).toBe("assets:checking");
        register.value = undefined;
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        expect(journalView.registerOf).toBeNull();
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        expect(journalView.registerOf).toBeNull();
    });

    it("holds a bounded number of blocks, evicting the furthest from where the table looks", async () => {
        serve(200 * BLOCK_SIZE);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        for (let block = 1; block < 120; block += 3) {
            journalView.ensure(block * BLOCK_SIZE, block * BLOCK_SIZE + 10);
            await vi.waitFor(() => expect(journalView.rowAt(block * BLOCK_SIZE)).not.toBeNull());
        }
        // The start of the view is long gone; the end is held.
        expect(journalView.rowAt(0)).toBeNull();
        expect(journalView.rowAt(118 * BLOCK_SIZE)).not.toBeNull();
    });

    it("pages the whole view oldest-first for the export", async () => {
        const {calls} = serve(2500);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.total).toBe(2500));
        const rows = await journalView.allRows();
        expect(rows).toHaveLength(2500);
        expect(rows[0].index).toBe(1);
        expect(rows.at(-1)?.index).toBe(2500);
        const pages = calls.filter((url) => url.searchParams.get("order") === "asc");
        expect(pages.map((url) => url.searchParams.get("limit"))).toEqual(["1000", "1000", "1000"]);
        // An export writes transactions: transfer pairs are not collapsed.
        expect(pages.every((url) => url.searchParams.get("collapse") === "false")).toBe(true);
        expect(calls.filter((url) => url.searchParams.get("order") !== "asc").every((url) => !url.searchParams.has("collapse"))).toBe(true);
    });

    it("locates a transaction through the engine", async () => {
        serve(10);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        vi.stubGlobal("fetch", (input: RequestInfo | URL) =>
            Promise.resolve(
                new Response(JSON.stringify(String(input).includes("/position") ? {generation: "g1", position: 7, date: "2026-01-01", total: 10} : {}))
            )
        );
        expect(await journalView.locate(3)).toEqual({generation: "g1", position: 7, date: "2026-01-01", total: 10});
    });

    describe("a pinned running balance", () => {
        const PIN = {account: "assets:checking", commodity: null};

        it("asks every block for the pin's columns, and the commodity only when one was chosen", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, PIN);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            const rows = calls.find((url) => url.pathname.endsWith("/rows"));
            expect(rows?.searchParams.get("balance")).toBe("assets:checking");
            expect(rows?.searchParams.has("balanceCommodity")).toBe(false);

            journalView.sync(FAKE_ENGINE, "g1", ALL, {account: "assets:checking", commodity: "EUR"});
            await vi.waitFor(() => expect(calls.filter((url) => url.searchParams.get("balanceCommodity") === "EUR")).toHaveLength(1));
        });

        it("drops the held rows when the pin moves, as a filter change does", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            for (const pin of [PIN, {...PIN, commodity: "EUR"}, null]) {
                journalView.sync(FAKE_ENGINE, "g1", ALL, pin);
                expect(journalView.rowAt(0)).toBeNull();
                await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            }
            expect(rowsCalls(calls)).toEqual([0, 0, 0, 0]);
            expect(journalView.query?.pin).toBeNull();
        });

        it("is a no-op for the same pin, compared by value", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, PIN);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.sync(FAKE_ENGINE, "g1", {...ALL, accounts: new Set<string>()}, {...PIN});
            expect(rowsCalls(calls)).toEqual([0]);
        });

        it("pages the export with the pin too", async () => {
            const {calls} = serve(5);
            journalView.sync(FAKE_ENGINE, "g1", ALL, PIN);
            await vi.waitFor(() => expect(journalView.total).toBe(5));
            await journalView.allViewRows();
            const pages = calls.filter((url) => url.searchParams.get("order") === "asc");
            expect(pages.every((url) => url.searchParams.get("balance") === "assets:checking")).toBe(true);
        });
    });

    describe("reading every row for an export", () => {
        /** Serve 1,500 rows, and change the journal after each of the first `times` pages. */
        function changing(times: number): URL[] {
            const {calls, generation} = serve(1500);
            const answer = globalThis.fetch;
            let left = times;
            vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
                const response = await answer(input);
                if (new URL(String(input)).searchParams.get("order") === "asc" && left > 0) {
                    left -= 1;
                    generation.value = `g${times - left + 1}`;
                }
                return response;
            });
            return calls;
        }

        it("starts again when the journal changes between two pages", async () => {
            changing(1);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            const rows = await journalView.allViewRows();
            expect(rows).toHaveLength(1500);
            expect(new Set(rows.map((row) => row.txn.description.split(":")[0]))).toEqual(new Set(["g2"]));
        });

        it("says so when the journal will not hold still", async () => {
            changing(1000);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await expect(journalView.allViewRows()).rejects.toThrow("kept changing");
        });
    });

    // The recognition mode is a different list; the expanded
    // months are a re-read of the same one.
    describe("recognition rows", () => {
        const GROUPED = {mode: "group" as const, expand: [] as string[]};

        it("sends the mode and the expanded months on rows, summary and position", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, {mode: "hide", expand: ["2026-11", "2026-10"]});
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            const rows = calls.find((url) => url.pathname.endsWith("/rows"));
            const summary = calls.find((url) => url.pathname.endsWith("/summary"));
            for (const url of [rows, summary]) {
                expect(url?.searchParams.get("recognition")).toBe("hide");
                expect(url?.searchParams.get("expand")).toBe("2026-10,2026-11");
            }
        });

        it("sends nothing for the default (grouped, nothing expanded), and treats it as the helpers-off query", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, null);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            const before = calls.length;
            // Learning that the helpers are on (null → grouped) is the same list.
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, GROUPED);
            expect(calls).toHaveLength(before);
            const rows = calls.find((url) => url.pathname.endsWith("/rows"));
            expect(rows?.searchParams.has("recognition")).toBe(false);
            expect(rows?.searchParams.has("expand")).toBe(false);
        });

        it("drops the held rows when the mode changes: a different list", async () => {
            serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, GROUPED);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, {mode: "show", expand: []});
            expect(journalView.rowAt(0)).toBeNull();
            expect(journalView.total).toBeNull();
        });

        it("keeps the held rows on screen while an expanded month re-reads them", async () => {
            const {calls} = serve(10);
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, GROUPED);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.sync(FAKE_ENGINE, "g1", ALL, null, {mode: "group", expand: ["2026-11"]});
            // Still there (stale) — no flash of skeletons.
            expect(journalView.rowAt(0)).not.toBeNull();
            journalView.ensure(0, 10);
            await vi.waitFor(() =>
                expect(calls.filter((url) => url.searchParams.get("expand") === "2026-11" && url.pathname.endsWith("/rows"))).toHaveLength(1)
            );
            // A block read with the month expanded is current: asking again fetches nothing.
            const settled = calls.length;
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.ensure(0, 10);
            expect(calls).toHaveLength(settled);
        });
    });

    // The layout is fetched only while a caller wants it, held per
    // view key like the summary, and dropped with the list.
    describe("the layout", () => {
        /** `serve`, plus a layout route answering one run of `count` rows tagged by the request's query. */
        function serveWithLayout(count: number): {calls: URL[]; generation: {value: string}} {
            const served = serve(count);
            const rest = globalThis.fetch;
            vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
                const url = new URL(String(input));
                if (!url.pathname.endsWith("/api/journal/layout")) return rest(input);
                served.calls.push(url);
                // `lines` tells the tests which question was answered: 3 for a search, 2 otherwise.
                const lines = url.searchParams.get("q") === null ? 2 : 3;
                const body = {generation: served.generation.value, total: count, runs: [[lines, false, count]]};
                return Promise.resolve(new Response(JSON.stringify(body)));
            });
            return served;
        }
        const layoutCalls = (calls: URL[]): URL[] => calls.filter((url) => url.pathname.endsWith("/layout"));

        it("is never fetched while nobody wants it", async () => {
            const {calls} = serveWithLayout(500);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.sync(FAKE_ENGINE, "g2", ALL);
            journalView.sync(FAKE_ENGINE, "g2", {...ALL, query: "rent"});
            await vi.waitFor(() => expect(journalView.summary?.generation).toBe("g1"));
            expect(layoutCalls(calls)).toEqual([]);
            expect(journalView.wantLayout).toBe(false);
            expect(journalView.layout).toBeNull();
        });

        it("is fetched for the current view as soon as it is wanted, and with every sync after", async () => {
            const {calls, generation} = serveWithLayout(500);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            journalView.setWantLayout(true);
            await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
            expect(journalView.layout).toEqual({generation: "g1", total: 500, runs: [[2, false, 500]]});
            expect(layoutCalls(calls)).toHaveLength(1);

            // A generation change re-reads it; the old one stays until the new one lands.
            generation.value = "g2";
            journalView.sync(FAKE_ENGINE, "g2", ALL);
            expect(journalView.layout?.generation).toBe("g1");
            await vi.waitFor(() => expect(journalView.layout?.generation).toBe("g2"));
            expect(layoutCalls(calls)).toHaveLength(2);
        });

        it("is dropped on a filter, pin or recognition change and re-read for the new list", async () => {
            const {calls} = serveWithLayout(500);
            journalView.setWantLayout(true);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await vi.waitFor(() => expect(journalView.layout).not.toBeNull());

            journalView.sync(FAKE_ENGINE, "g1", {...ALL, query: "rent"});
            expect(journalView.layout).toBeNull();
            await vi.waitFor(() => expect(journalView.layout?.runs[0]?.[0]).toBe(3));
            expect(layoutCalls(calls).at(-1)?.searchParams.get("q")).toBe("rent");

            journalView.sync(FAKE_ENGINE, "g1", ALL, {account: "assets:checking", commodity: "EUR"});
            expect(journalView.layout).toBeNull();
            await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
            const pinned = layoutCalls(calls).at(-1);
            expect(pinned?.searchParams.get("balance")).toBe("assets:checking");
            expect(pinned?.searchParams.has("balanceCommodity")).toBe(false);

            journalView.sync(FAKE_ENGINE, "g1", ALL, null, {mode: "show", expand: []});
            expect(journalView.layout).toBeNull();
            await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
            expect(layoutCalls(calls).at(-1)?.searchParams.get("recognition")).toBe("show");
        });

        it("ignores an answer for a list the view has left", async () => {
            const {calls} = serveWithLayout(500);
            // Hold back the first (unfiltered) answer until after the second has landed.
            let release: () => void = () => undefined;
            const held = new Promise<void>((resolve) => (release = resolve));
            const rest = globalThis.fetch;
            vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
                const url = new URL(String(input));
                if (url.pathname.endsWith("/api/journal/layout") && url.searchParams.get("q") === null) await held;
                return rest(input);
            });
            journalView.setWantLayout(true);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            journalView.sync(FAKE_ENGINE, "g1", {...ALL, query: "rent"});
            await vi.waitFor(() => expect(journalView.layout?.runs[0]?.[0]).toBe(3));
            release();
            await vi.waitFor(() => expect(layoutCalls(calls)).toHaveLength(2));
            await new Promise((resolve) => setTimeout(resolve, 0));
            expect(journalView.layout?.runs[0]?.[0]).toBe(3);
        });

        it("is dropped, and no longer fetched, once unwanted", async () => {
            const {calls} = serveWithLayout(500);
            journalView.setWantLayout(true);
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
            journalView.setWantLayout(false);
            expect(journalView.layout).toBeNull();
            journalView.sync(FAKE_ENGINE, "g2", ALL);
            await vi.waitFor(() => expect(journalView.summary).not.toBeNull());
            expect(layoutCalls(calls)).toHaveLength(1);
        });

        it("reports a malformed layout as the view's error", async () => {
            serve(500);
            const rest = globalThis.fetch;
            vi.stubGlobal("fetch", (input: RequestInfo | URL) =>
                new URL(String(input)).pathname.endsWith("/api/journal/layout")
                    ? Promise.resolve(new Response(JSON.stringify({generation: "g1", total: 500, runs: [[2, false, 499]]})))
                    : rest(input)
            );
            journalView.sync(FAKE_ENGINE, "g1", ALL);
            await vi.waitFor(() => expect(journalView.summary).not.toBeNull());
            await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
            journalView.setWantLayout(true);
            await vi.waitFor(() => expect(journalView.error).toMatch(/runs count 499 rows, total is 500/));
            expect(journalView.layout).toBeNull();
        });
    });
});

describe("UNIT journalView errors", () => {
    /** Like `serve`, but the rows (or summary) route fails until `heal()` is called. */
    function failing(what: "rows" | "summary", count = 10): {heal: () => void} {
        let broken = true;
        vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
            const url = new URL(String(input));
            const isRows = url.pathname.endsWith("/api/journal/rows");
            const isSummary = url.pathname.endsWith("/api/journal/summary");
            if (broken && ((what === "rows" && isRows) || (what === "summary" && isSummary)))
                return Promise.resolve(new Response(JSON.stringify({error: "engine exploded"}), {status: 500}));
            if (isSummary) return Promise.resolve(new Response(JSON.stringify(summaryBody(count, {generation: "g1"}))));
            if (isRows) {
                const rows = Array.from({length: count}, (_, i) => wireRow(txn(count - i)));
                return Promise.resolve(new Response(JSON.stringify({generation: "g1", total: count, offset: 0, rows})));
            }
            if (url.pathname.endsWith("/api/journal/layout"))
                return Promise.resolve(new Response(JSON.stringify({generation: "g1", total: count, runs: [[2, false, count]]})));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        return {heal: () => (broken = false)};
    }

    it("keeps a failed first block's error even after the summary loads, and retries it", async () => {
        const engine = failing("rows");
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowsError).not.toBeNull());
        await vi.waitFor(() => expect(journalView.summary).not.toBeNull());
        // The summary's success must not wipe the rows' failure.
        expect(journalView.rowsError).not.toBeNull();
        expect(journalView.summaryError).toBeNull();
        expect(journalView.error).toBe(journalView.rowsError);
        engine.heal();
        journalView.retry();
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        expect(journalView.rowsError).toBeNull();
        expect(journalView.error).toBeNull();
    });

    it("keeps a failed summary's error after the layout loads, and forgets it for another filter", async () => {
        const engine = failing("summary");
        journalView.setWantLayout(true);
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.summaryError).not.toBeNull());
        await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
        expect(journalView.summaryError).not.toBeNull();
        engine.heal();
        journalView.sync(FAKE_ENGINE, "g1", {...ALL, query: "coffee"});
        expect(journalView.summaryError).toBeNull();
    });

    it("keeps a failed summary's error after a block loads", async () => {
        failing("summary");
        journalView.sync(FAKE_ENGINE, "g1", ALL);
        await vi.waitFor(() => expect(journalView.rowAt(0)).not.toBeNull());
        await vi.waitFor(() => expect(journalView.summaryError).not.toBeNull());
        expect(journalView.rowsError).toBeNull();
        expect(journalView.error).toBe(journalView.summaryError);
    });
});
