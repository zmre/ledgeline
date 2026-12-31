// The filter the reports share: what typing does to it, and what doesn't.
//
// The rule under test is the split between the field's text and the filter in
// use. Half a word is typed on the way to nearly every filter, and half a word
// usually finds nothing or can't be read, so believing it would empty the
// report on screen, or raise an error, under someone who is only typing.

import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine, journalInfoBody, routes} from "#lib/testing/fakeEngine.js";
import {journal} from "./journal.svelte";
import {followBooks, PATIENCE_MS, reportFilter, SETTLE_MS, withinReport} from "./reportFilter.svelte";

const UNREADABLE = "`date:` can't be used in this filter.";
/** What each filter picks; anything else picks nothing. */
const PICKS: Record<string, number> = {":js": 179, ":js:software": 12};

/** Every filter the engine was asked about, in order. */
let asked: string[] = [];

function preview(url: string): Response {
    const q = new URL(url).searchParams.get("q") ?? "";
    asked.push(q);
    const error = q.startsWith("date:") ? UNREADABLE : null;
    return Response.json({transactions: error === null ? (PICKS[q] ?? 0) : null, totalTransactions: 403, error});
}

function engine(table: Record<string, unknown> = {}): void {
    const rest = routes(table);
    vi.stubGlobal("fetch", (url: string) => (String(url).includes("/api/filter/preview") ? Promise.resolve(preview(String(url))) : rest(String(url))));
}

beforeEach(async () => {
    await connectFakeEngine();
    engine();
    asked = [];
    vi.useFakeTimers();
});

afterEach(async () => {
    await reportFilter.apply("");
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

const pause = (ms: number): Promise<unknown> => vi.advanceTimersByTimeAsync(ms);

describe("STORE reportFilter — typing", () => {
    it("filters once the typing pauses, asking about the finished word only", async () => {
        for (const text of [":", ":j", ":js"]) {
            reportFilter.write(text);
            await pause(100);
        }
        expect(reportFilter.applied).toBe("");
        await pause(SETTLE_MS);
        expect(asked).toEqual([":js"]);
        expect(reportFilter.applied).toBe(":js");
        expect(reportFilter.picked?.transactions).toBe(179);
        expect(reportFilter.param).toEqual({q: ":js"});
    });

    it("says nothing about half a word that can't be read, or finds nothing, until the typing has stopped", async () => {
        await reportFilter.apply(":js");
        for (const half of ["date:2026", "zz"]) {
            reportFilter.write(half);
            await pause(SETTLE_MS + PATIENCE_MS - 1);
            expect({applied: reportFilter.applied, problem: reportFilter.problem}).toEqual({applied: ":js", problem: null});
            reportFilter.write(":js");
            await pause(SETTLE_MS + PATIENCE_MS);
            expect({applied: reportFilter.applied, problem: reportFilter.problem}).toEqual({applied: ":js", problem: null});
        }
    });

    it("believes it after a longer pause, keeping the last good filter in use for one that can't be read", async () => {
        await reportFilter.apply(":js");
        reportFilter.write("date:2026");
        await pause(SETTLE_MS + PATIENCE_MS);
        expect({applied: reportFilter.applied, problem: reportFilter.problem}).toEqual({applied: ":js", problem: UNREADABLE});
        reportFilter.write("zz");
        await pause(SETTLE_MS + PATIENCE_MS);
        expect({applied: reportFilter.applied, picked: reportFilter.picked?.transactions, problem: reportFilter.problem}).toEqual({
            applied: "zz",
            picked: 0,
            problem: null,
        });
    });

    it("drops an answer the text has moved on from", async () => {
        const slow = Promise.withResolvers<Response>();
        const later = globalThis.fetch;
        vi.stubGlobal("fetch", (url: string) => (String(url).endsWith("q=%3Ajs") ? slow.promise : later(url)));
        reportFilter.write(":js");
        await pause(SETTLE_MS);
        reportFilter.write(":js:software");
        await pause(SETTLE_MS);
        slow.resolve(Response.json({transactions: 179, totalTransactions: 403, error: null}));
        await pause(0);
        expect(reportFilter.applied).toBe(":js:software");
    });
});

describe("STORE reportFilter — meant", () => {
    it("believes Enter at once, whatever it finds", async () => {
        reportFilter.write("date:2026");
        await reportFilter.apply();
        expect(reportFilter.problem).toBe(UNREADABLE);
    });

    it("clears at once, without asking the engine", async () => {
        await reportFilter.apply(":js");
        asked = [];
        reportFilter.clear();
        expect({text: reportFilter.text, applied: reportFilter.applied, param: reportFilter.param, within: reportFilter.within}).toEqual({
            text: "",
            applied: "",
            param: {},
            within: undefined,
        });
        expect(asked).toEqual([]);
    });

    it("filters by it when the engine can't be asked, so the reports say what is wrong", async () => {
        vi.stubGlobal("fetch", () => Promise.reject(new TypeError("offline")));
        await reportFilter.apply(":js");
        expect({applied: reportFilter.applied, picked: reportFilter.picked, problem: reportFilter.problem}).toEqual({
            applied: ":js",
            picked: null,
            problem: null,
        });
    });

    it("holds the journal opened from a figure to it", async () => {
        expect(withinReport({accounts: ["income"]}).within).toBeUndefined();
        await reportFilter.apply(":js");
        expect(withinReport({accounts: ["income"]})).toEqual({accounts: ["income"], within: ":js"});
    });
});

describe("STORE reportFilter — on Holdings", () => {
    const NORD = {stocks: ["Nordlys Shipping · NORD"], accounts: false, spelledOut: "cur:NORD" as string | null};
    /** Holdings finds a stock by the word; the other pages find no account. */
    function books(found = NORD): void {
        vi.stubGlobal("fetch", (url: string) => {
            const at = new URL(url).searchParams.get("in") ?? "";
            asked.push(at);
            return Promise.resolve(
                Response.json({transactions: at === "holdings" ? 2 : 0, totalTransactions: 403, error: null, ...(at === "holdings" && {found})})
            );
        });
    }
    afterEach(() => reportFilter.moveTo("reports"));

    it("keeps the text and asks again what it means when the page changes", async () => {
        books();
        reportFilter.moveTo("holdings");
        await reportFilter.apply("nord");
        expect(reportFilter.picked).toEqual({transactions: 2, totalTransactions: 403, error: null, found: NORD});

        reportFilter.moveTo("reports");
        // Never what the other page made of it, not even while asking.
        expect(reportFilter.picked).toBeNull();
        await pause(0);
        expect({text: reportFilter.text, applied: reportFilter.applied, picked: reportFilter.picked?.transactions}).toEqual({
            text: "nord",
            applied: "nord",
            picked: 0,
        });
        expect(asked).toEqual(["holdings", "reports"]);
    });

    it("reads what was typed as the page it lands on does", async () => {
        books();
        reportFilter.moveTo("holdings");
        const typed = reportFilter.apply("nord");
        reportFilter.moveTo("reports");
        await typed;
        expect(reportFilter.picked?.found).toBeNull();
        expect(asked).toEqual(["holdings", "reports"]);
    });

    it("goes to the journal, where the word is an account, spelled out", async () => {
        books();
        reportFilter.moveTo("holdings");
        await reportFilter.apply("nord");
        expect(reportFilter.within).toBe("cur:NORD");
        reportFilter.moveTo("reports");
        await pause(0);
        expect(reportFilter.within).toBe("nord");
    });

    it("leaves out of the journal's address what can't be spelled out, and says which filter that was", async () => {
        books({...NORD, spelledOut: null});
        reportFilter.moveTo("holdings");
        await reportFilter.apply("nord");
        expect(reportFilter.within).toBeUndefined();
        expect(withinReport({accounts: ["assets"]})).toEqual({accounts: ["assets"], notWithin: "nord"});
    });

    it("waits to be told what the word found before a row opens the journal", async () => {
        const slow = Promise.withResolvers<Response>();
        await reportFilter.apply("nord");
        vi.stubGlobal("fetch", () => slow.promise);
        reportFilter.moveTo("holdings");
        const opened = vi.fn();
        void reportFilter.read().then(() => opened(withinReport({accounts: ["assets"]})));
        await pause(50);
        expect(opened).not.toHaveBeenCalled();
        slow.resolve(Response.json({transactions: 2, totalTransactions: 403, error: null, found: NORD}));
        await pause(0);
        expect(opened).toHaveBeenCalledExactlyOnceWith({accounts: ["assets"], within: "cur:NORD"});
    });

    it("doesn't wait for good when the engine can't be asked", async () => {
        await reportFilter.apply("nord");
        vi.stubGlobal("fetch", () => Promise.reject(new TypeError("offline")));
        reportFilter.moveTo("holdings");
        await reportFilter.read();
        expect(withinReport({accounts: ["assets"]}).within).toBe("nord");
    });
});

describe("STORE reportFilter — the books", () => {
    let stop = (): void => undefined;
    afterEach(() => stop());
    const follow = (): void => {
        stop = $effect.root(followBooks);
        flushSync();
    };
    const open = async (file: string, generation: string): Promise<void> => {
        engine({"/api/journal": journalInfoBody({file, generation})});
        await journal.refresh({force: true});
        flushSync();
        await pause(0);
    };

    it("takes the filter a page was opened with, and holds the page until the engine has read it", async () => {
        reportFilter.restore("?tab=bs&q=%3Ajs");
        expect({text: reportFilter.text, applied: reportFilter.applied, waiting: reportFilter.waiting}).toEqual({text: ":js", applied: "", waiting: true});
        follow();
        await pause(0);
        expect({applied: reportFilter.applied, waiting: reportFilter.waiting}).toEqual({applied: ":js", waiting: false});
    });

    it("shows everything, and why, for one that can't be read", async () => {
        reportFilter.restore("?q=date:2026");
        follow();
        await pause(0);
        expect({applied: reportFilter.applied, waiting: reportFilter.waiting, problem: reportFilter.problem}).toEqual({
            applied: "",
            waiting: false,
            problem: UNREADABLE,
        });
    });

    it("starts unfiltered from a URL without one", () => {
        reportFilter.restore("?tab=bs");
        expect({text: reportFilter.text, waiting: reportFilter.waiting}).toEqual({text: "", waiting: false});
    });

    it("counts again when the books change, and is dropped for other books", async () => {
        follow();
        await open("/books/home.journal", "one");
        await reportFilter.apply(":js");
        PICKS[":js"] = 180;
        await open("/books/home.journal", "two");
        PICKS[":js"] = 179;
        expect(reportFilter.picked?.transactions).toBe(180);
        await open("/books/other.journal", "three");
        expect({text: reportFilter.text, applied: reportFilter.applied}).toEqual({text: "", applied: ""});
    });
});
