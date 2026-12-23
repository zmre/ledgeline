import {describe, expect, it} from "vitest";
import {
    accountRows,
    commodityOf,
    commodityOfTerm,
    commodityTerm,
    convertOf,
    groupingOf,
    isCommodityWarning,
    measureOf,
    stepBy,
    toggleAccount,
    whenPresetOf,
    whenPresets,
    withCommodity,
    withConvert,
    withGrouping,
    withMeasure,
    withWhen,
} from "./builder";
import type {SourceForm} from "./types";

const form = (over: Partial<SourceForm> = {}): SourceForm => ({
    command: "balance",
    accounts: ["expenses"],
    filters: [],
    begin: null,
    end: null,
    period: null,
    interval: null,
    pivot: null,
    depth: null,
    valuation: null,
    valuationArg: null,
    budget: false,
    budgetArg: null,
    count: false,
    historical: false,
    by: null,
    buckets: null,
    detail: false,
    other: [],
    argsFiles: [],
    ...over,
});

describe("steps", () => {
    it("move and stop at the ends", () => {
        expect(stepBy("what", 1)).toBe("measure");
        expect(stepBy("what", -1)).toBe("what");
        expect(stepBy("commodity", 1)).toBe("commodity");
    });
});

describe("measure", () => {
    it("reads one measure and sets exactly one flag", () => {
        expect(measureOf(form())).toBe("change");
        expect(measureOf(form({historical: true}))).toBe("balance");
        expect(measureOf(form({count: true, historical: true}))).toBe("count");
        expect(measureOf(form({budget: true, budgetArg: "x"}))).toBe("budget");
        const balance = withMeasure(form({count: true, budget: true, budgetArg: "x"}), "balance");
        expect([balance.historical, balance.count, balance.budget, balance.budgetArg]).toEqual([true, false, false, null]);
        expect(withMeasure(form({budget: true, budgetArg: "g"}), "budget").budgetArg).toBe("g");
        expect(measureOf(withMeasure(form({historical: true}), "change"))).toBe("change");
    });
});

describe("when", () => {
    const presets = whenPresets(["this month", "last year"], ["6 months ago"]);

    it("offers starts and named periods", () => {
        expect(presets.map((p) => p.label)).toEqual(["Since 6 months ago", "This month", "Last year"]);
    });

    it("sets one kind of date and reads it back", () => {
        const six = withWhen(form({period: "this year", end: "2026-12"}), presets[0]);
        expect([six.begin, six.period, six.end]).toEqual(["6 months ago", null, null]);
        expect(whenPresetOf(six, presets)).toBe("begin:6 months ago");
        const month = withWhen(six, presets[1]);
        expect([month.begin, month.period]).toEqual([null, "this month"]);
        expect(whenPresetOf(month, presets)).toBe("period:this month");
        expect(whenPresetOf(form({begin: "2026-01"}), presets)).toBe("");
        expect(whenPresetOf(form({begin: "6 months ago", end: "2026-12"}), presets)).toBe("");
    });
});

describe("group by", () => {
    it("is one of none, pivot or depth", () => {
        expect(groupingOf(form())).toBe("none");
        expect(groupingOf(form({pivot: "payee"}))).toBe("pivot");
        expect(groupingOf(form({depth: "2"}))).toBe("depth");
        const pivot = withGrouping(form({depth: "2"}), "pivot", "customer");
        expect([pivot.pivot, pivot.depth]).toEqual(["customer", null]);
        expect(withGrouping(form(), "pivot").pivot).toBe("payee");
        expect(withGrouping(form(), "depth").depth).toBe("1");
        const none = withGrouping(pivot, "none");
        expect([none.pivot, none.depth]).toEqual([null, null]);
    });
});

describe("commodity", () => {
    it("writes cur: as an escaped regular expression and reads it back", () => {
        expect(commodityTerm("$")).toBe("cur:\\$");
        expect(commodityTerm("EUR")).toBe("cur:EUR");
        expect(commodityTerm("A.B")).toBe("cur:A\\.B");
        expect(commodityOfTerm("cur:\\$")).toBe("$");
        expect(commodityOfTerm("cur:A\\.B")).toBe("A.B");
        expect(commodityOfTerm("cur:E.*")).toBeNull();
        expect(commodityOfTerm("tag:x")).toBeNull();
    });

    it("keeps one commodity, replacing the last, other filters kept", () => {
        const one = withCommodity(form({filters: ["tag:trail", "cur:EUR"]}), "$");
        expect(one.filters).toEqual(["tag:trail", "cur:\\$"]);
        expect(commodityOf(one)).toBe("$");
        expect(withCommodity(one, null).filters).toEqual(["tag:trail"]);
        expect(commodityOf(form({filters: ["cur:a", "cur:b"]}))).toBeNull();
    });

    it("converts with -X and undoes only its own valuation", () => {
        const x = withConvert(form(), "EUR");
        expect([x.valuation, x.valuationArg]).toEqual(["exchange", "EUR"]);
        expect(convertOf(x)).toBe("EUR");
        expect(convertOf(withConvert(x, null))).toBeNull();
        expect(withConvert(form({valuation: "cost"}), null).valuation).toBe("cost");
    });

    it("recognises the renderer's commodity warnings", () => {
        // As reporter-core's renderer writes them (render/data.rs).
        expect(isCommodityWarning("line 3: this shows only $, and the data also has EUR; to choose, add `commodity=$` or `commodity=EUR`")).toBe(true);
        expect(isCommodityWarning("`commodity=X`: the data has no X, so this shows $")).toBe(true);
        expect(isCommodityWarning("unknown option `foo`")).toBe(false);
    });
});

describe("the account tree", () => {
    const accounts = [
        {name: "expenses:food", kind: "expense", postings: 3},
        {name: "assets", kind: "asset", postings: 0},
        {name: "expenses", kind: "expense", postings: 0},
        {name: "assets:cash", kind: "cash", postings: 2},
        {name: "expenses:fuel", kind: "expense", postings: 1},
    ];

    it("lists parents before children with their depth", () => {
        const rows = accountRows(accounts);
        expect(rows.map((r) => `${r.depth}:${r.leaf}`)).toEqual(["0:assets", "1:cash", "0:expenses", "1:food", "1:fuel"]);
    });

    it("filters by every word and keeps the matches' parents", () => {
        expect(accountRows(accounts, "foo").map((r) => r.name)).toEqual(["expenses", "expenses:food"]);
        expect(accountRows(accounts, "exp fu").map((r) => r.name)).toEqual(["expenses", "expenses:fuel"]);
        expect(accountRows(accounts, "nothing")).toEqual([]);
    });

    it("toggles accounts in and out", () => {
        expect(toggleAccount(["a"], "b")).toEqual(["a", "b"]);
        expect(toggleAccount(["a", "b"], "a")).toEqual(["b"]);
    });
});
