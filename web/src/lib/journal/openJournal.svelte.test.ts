// Opening the journal from a figure on Holdings can wait: what a word found
// there is asked of the engine first. The person may have moved on by then.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {filters} from "#lib/stores/filters.svelte.js";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine, routes} from "#lib/testing/fakeEngine.js";
import {fakeGoto, fakePage} from "#lib/testing/fakeRoute.svelte.js";
import {openFromReport} from "./openJournal.js";

vi.mock("$app/state", async () => ({page: (await import("#lib/testing/fakeRoute.svelte.js")).fakePage}));
vi.mock("$app/navigation", async () => ({goto: (await import("#lib/testing/fakeRoute.svelte.js")).fakeGoto}));

/** Lets the engine say what a word finds on Holdings. */
let answer: () => void = () => undefined;

beforeEach(async () => {
    await connectFakeEngine();
    const rest = routes({});
    vi.stubGlobal("fetch", (url: string) => {
        const {pathname, searchParams} = new URL(url);
        if (pathname !== "/api/filter/preview") return rest(url);
        const holdings = searchParams.get("in") === "holdings";
        const found = holdings ? {stocks: ["Total Market · VTI"], accounts: false, spelledOut: "cur:VTI"} : undefined;
        const body = {transactions: 2, totalTransactions: 9, error: null, ...(found && {found})};
        if (!holdings) return Promise.resolve(Response.json(body));
        return new Promise<Response>((resolve) => (answer = () => resolve(Response.json(body))));
    });
    filters.reset();
    await reportFilter.apply("vti");
    await fakeGoto("/holdings");
    reportFilter.moveTo("holdings");
});

afterEach(async () => {
    answer();
    await reportFilter.apply("");
    reportFilter.moveTo("reports");
    filters.reset();
    vi.unstubAllGlobals();
});

const opening = (): Promise<void> => openFromReport({accounts: ["assets:broker"], preset: "all"});

describe("the journal opened from a holding", () => {
    it("opens once the engine has said what the filter finds", async () => {
        const opened = opening();
        expect(fakePage.url.pathname).toBe("/holdings");
        answer();
        await opened;
        expect(fakePage.url.pathname).toBe("/");
        expect([...filters.value.accounts]).toEqual(["assets:broker"]);
        expect(filters.value.within).toBe("cur:VTI");
    });

    it("doesn't pull back someone who has gone to another page", async () => {
        const opened = opening();
        await fakeGoto("/budget");
        answer();
        await opened;
        expect(fakePage.url.pathname).toBe("/budget");
        expect([...filters.value.accounts]).toEqual([]);
    });

    it("doesn't open for a filter that is no longer the one in use", async () => {
        const opened = opening();
        await reportFilter.apply("");
        answer();
        await opened;
        expect(fakePage.url.pathname).toBe("/holdings");
        expect([...filters.value.accounts]).toEqual([]);
    });
});
