// The flows fetch is gated on somebody looking at it.
//
// The diagrams live behind their OWN endpoint partly so a shut panel costs
// nothing: building them is a second pass over every posting in the window, on
// top of the statement's. A gate that only checked the tab threw that away, and
// nothing about the screen would look wrong while it did, which is exactly the
// kind of cost that survives a review.
//
// The effect is driven here rather than the page: `loadFlowsWhenWatched` IS the
// page's effect (the page only supplies the tab and the window), so this
// exercises the real code path, not a copy of it.

import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {AS_RECORDED, commodityQuery} from "#lib/components/commodityChoice.js";
import {FLOW_REPORT} from "#lib/testing/flowsFixture.js";
import {journalInfoBody} from "#lib/testing/fakeEngine.js";
import {loadFlowsWhenWatched, sameFlowsQuery, type FlowsQueryParams} from "./flows.svelte";
import {journal} from "./journal.svelte";
import {settings} from "./settings.svelte";

const QUERY: FlowsQueryParams = {from: "2026-01-01", to: "2026-07-08", ...commodityQuery(AS_RECORDED)};

/** URLs the gate actually asked for, in order. */
let requested: string[] = [];
let stop: () => void = () => {};

/** Run the page's effect inside a root, and return a handle that flushes it. */
function watch(tab: () => string, query: FlowsQueryParams = QUERY): void {
    stop = $effect.root(() => {
        loadFlowsWhenWatched(() => ({tab: tab(), query}));
    });
    flushSync();
}

beforeEach(async () => {
    requested = [];
    vi.stubGlobal("fetch", (input: string) => {
        const url = String(input);
        requested.push(url);
        // `setServerUrl` probes /version before it will store anything, and it
        // wants a bare JSON string back.
        const body = url.endsWith("/version") ? "1.52" : FLOW_REPORT;
        return Promise.resolve(new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}}));
    });
    await settings.setServerUrl("http://engine");
});

afterEach(() => {
    stop();
    vi.unstubAllGlobals();
    settings.flowsInOpen = true;
    settings.flowsOutOpen = true;
});

describe("UNIT flows are fetched only while a panel is watching", () => {
    it("issues nothing when both panels are shut", () => {
        settings.flowsInOpen = false;
        settings.flowsOutOpen = false;
        requested = [];

        watch(() => "is");

        expect(requested).toEqual([]);
    });

    it("issues exactly one request when a shut panel is expanded", () => {
        settings.flowsInOpen = false;
        settings.flowsOutOpen = false;
        requested = [];
        watch(() => "is");

        // The flags are read INSIDE the effect, which is what makes this fire.
        settings.flowsInOpen = true;
        flushSync();

        expect(requested.length).toBe(1);
        expect(requested[0]).toContain("/api/reports/incomestatement/flows");
        expect(requested[0]).toContain("from=2026-01-01");
        expect(requested[0]).toContain("to=2026-07-08");
    });

    it("issues nothing on a tab that draws no diagrams, however open the panels are", () => {
        requested = [];
        watch(() => "bs");

        expect(settings.flowsInOpen).toBe(true);
        expect(requested).toEqual([]);
    });

    it("fetches once the P&L tab is the one being viewed", () => {
        // A real signal, as `params.tab` is on the page: the effect has to
        // re-run off the tab itself, not off something else that happened to
        // change at the same moment.
        const nav = $state({tab: "bs"});
        requested = [];
        watch(() => nav.tab);
        expect(requested).toEqual([]);

        nav.tab = "is";
        flushSync();

        expect(requested.length).toBe(1);
    });
});

describe("UNIT flows follow the P&L's Commodities choice", () => {
    it("asks for the diagrams in the statement's own choice", () => {
        requested = [];
        watch(() => "is", {...QUERY, ...commodityQuery({showIn: "₹", atCost: true, except: ["POINTS"]})});

        const url = new URL(requested[0] ?? "http://engine/");
        expect(url.searchParams.get("valueIn")).toBe("₹");
        expect(url.searchParams.get("atCost")).toBe("1");
        expect(url.searchParams.get("except")).toBe("POINTS");
        expect(url.searchParams.has("value")).toBe(false);
    });

    it("asks as recorded by default", () => {
        requested = [];
        watch(() => "is");

        expect(new URL(requested[0] ?? "http://engine/").searchParams.get("value")).toBe("none");
    });

    it("tells two choices apart, so a diagram for one is never shown under the other", () => {
        expect(sameFlowsQuery(QUERY, {...QUERY})).toBe(true);
        expect(sameFlowsQuery(QUERY, {...QUERY, ...commodityQuery({showIn: "$", atCost: false, except: []})})).toBe(false);
    });
});

describe("UNIT flows follow the journal", () => {
    it("refetches when the journal changes under the open P&L (a refresh, an edit on disk)", async () => {
        let generation = "g-1";
        vi.stubGlobal("fetch", (input: string) => {
            const url = String(input);
            requested.push(url);
            const body = url.endsWith("/version") ? "1.52" : url.endsWith("/api/journal") ? journalInfoBody({generation}) : FLOW_REPORT;
            return Promise.resolve(new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}}));
        });
        await journal.refresh({force: true});
        watch(() => "is");
        const flowsAsked = (): number => requested.filter((url) => url.includes("/flows")).length;
        const before = flowsAsked();

        await journal.refresh({force: true});
        flushSync();
        expect(flowsAsked(), "the same snapshot again is not a change").toBe(before);

        generation = "g-2";
        await journal.refresh({force: true});
        flushSync();
        expect(flowsAsked()).toBe(before + 1);
    });
});
