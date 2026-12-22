// The Net Worth and Cash Flow charts draw exactly their tables: these tests
// hold the model to the rows `ReportTable` renders (`compressPeriodRows`),
// figure for figure, and pin the rules for sides, colours and commodity.

import {readFileSync} from "node:fs";
import {describe, expect, it} from "vitest";
import {decodeCashFlowStatement, decodePeriodReport} from "#lib/api/nativeDecode.js";
import {dec, maAdd, maIsZero, maNeg, type MixedAmount} from "#lib/domain/money.js";
import {DEFAULT_PALETTE} from "#lib/format/palette.js";

const SLOTS = DEFAULT_PALETTE.categorical.length;
import {amountIn} from "#lib/projections/projectionView.js";
import type {PeriodReport, PeriodRow, PeriodRowKind} from "../types";
import {compressPeriodRows} from "./displayRows";
import {cashFlowChartReport} from "./cashFlowRows";
import {periodStack, slotsBySize, splitBySign, stackCommodity, stackSegments, type StackSegment} from "./periodStack";

/** The engine named no money (an older one): the chart draws the commodity most figures are in. */
const NO_MONEY: ReadonlySet<string> = new Set();
import {periodsOf} from "../test-helpers";

/** `{$: 12.34}`-style amounts from whole dollars, exact. */
const usd = (n: number): MixedAmount => (n === 0 ? new Map() : new Map([["$", dec(Math.round(n * 100), 2)]]));
const eur = (n: number): MixedAmount => (n === 0 ? new Map() : new Map([["EUR", dec(Math.round(n * 100), 2)]]));
const both = (dollars: number, euros: number): MixedAmount => maAdd(usd(dollars), eur(euros));

function row(account: string, values: MixedAmount[], kind?: PeriodRowKind): PeriodRow {
    const out: PeriodRow = {account, depth: account.split(":").length, values};
    if (kind !== undefined) out.kind = kind;
    return out;
}
const dollars = (account: string, values: number[], kind?: PeriodRowKind): PeriodRow => row(account, values.map(usd), kind);

function report(rows: PeriodRow[], totals: number[], buckets = totals.map((_, i) => `202${i}`)): PeriodReport {
    return {buckets, periods: periodsOf(buckets), rows, totals: totals.map(usd)};
}

const raw = (name: string): unknown => JSON.parse(readFileSync(new URL(`../../../../../fixtures/native/v1/${name}.json`, import.meta.url), "utf8"));
const golden = (name: string): PeriodReport => decodePeriodReport(raw(name));

/** The sample journal's own reports (fixtures/native/v1, depth 2). */
/** The cash-flow chart's input, as the tab builds it from the statement. */
const SAMPLE_CASH_FLOW = cashFlowChartReport(decodeCashFlowStatement(raw("cashflow")));
const SAMPLE_NET_WORTH = golden("networth");

/**
 * A sample-like deeper cash flow: a parent with its own postings
 * (`assets:bank`), a single-child chain the table collapses
 * (`assets:broker:cash`), an account that changes sign, and a second commodity.
 */
const CASH_FLOW: PeriodReport = {
    buckets: ["2026-01", "2026-02", "2026-03"],
    periods: periodsOf(["2026-01", "2026-02", "2026-03"]),
    rows: [
        row("assets", [both(50, 20), usd(-30), usd(20)]),
        row("assets:bank", [both(60, 20), usd(-20), usd(20)]),
        dollars("assets:bank:checking", [80, -60, 10]),
        dollars("assets:bank:savings", [-30, 30, 10]),
        row("assets:bank:wise", [eur(20), new Map(), new Map()]),
        dollars("assets:broker", [-10, -10, 0]),
        dollars("assets:broker:cash", [-10, -10, 0]),
    ],
    totals: [both(50, 20), usd(-30), usd(20)],
};

/** A deeper net worth: `assets` has postings of its own, and the mortgage is a collapsed chain. */
const NET_WORTH: PeriodReport = report(
    [
        dollars("assets", [1000, 1100, 1200], "asset"),
        dollars("assets:bank", [300, 350, 400], "asset"),
        dollars("assets:bank:checking", [200, 250, 300], "asset"),
        dollars("assets:bank:savings", [100, 100, 100], "asset"),
        dollars("assets:home", [650, 700, 750], "asset"),
        dollars("liabilities", [-500, -480, -460], "liability"),
        dollars("liabilities:mortgage", [-500, -480, -460], "liability"),
    ],
    [500, 620, 740],
    ["2024", "2025", "2026"]
);

/** Two roots, one with its own postings beside a child. */
const ROOTS: PeriodReport = report([dollars("assets", [100, -40]), dollars("assets:checking", [70, -40]), dollars("cash", [-5, 5])], [95, -35]);

const minus = (a: MixedAmount, b: MixedAmount): MixedAmount => maAdd(a, maNeg(b));
const total = (amounts: readonly MixedAmount[]): MixedAmount => amounts.reduce((acc, a) => maAdd(acc, a), new Map() as MixedAmount);

/** The segments that make up `account`'s table figure: its own, and every descendant's. */
const under = (segments: readonly StackSegment[], account: string): StackSegment[] =>
    segments.filter((s) => s.account === account || s.account.startsWith(`${account}:`));

/**
 * The agreement contract, asserted exactly on `MixedAmount`s and then on the
 * numbers actually drawn:
 *
 *   - per bucket, the segments sum to the table's Net;
 *   - every displayed row's value is its own segment (a leaf), or the sum of
 *     its descendants' segments plus its own-postings segment (a parent);
 *   - what is drawn per bucket sums to the net line, the net line is the
 *     table's Net in the charted commodity, and every table figure in that
 *     commodity is the sum of the drawn entities under it.
 */
function assertAgreement(r: PeriodReport): void {
    const display = compressPeriodRows(r.rows);
    const segments = stackSegments(display);

    r.buckets.forEach((_, b) => {
        expect(maIsZero(minus(total(segments.map((s) => s.values[b])), r.totals[b])), `bucket ${b} sums to Net`).toBe(true);
    });

    for (const shown of display) {
        const parts = under(segments, shown.row.account);
        const leaf = !display.some((other) => other.row.account.startsWith(`${shown.row.account}:`));
        if (leaf) {
            expect(parts.map((s) => [s.key, s.own])).toEqual([[shown.row.account, false]]);
            expect(parts[0].values).toBe(shown.row.values);
        }
        r.buckets.forEach((_, b) => {
            expect(maIsZero(minus(total(parts.map((s) => s.values[b])), shown.row.values[b])), `${shown.row.account} bucket ${b}`).toBe(true);
        });
    }

    const stack = periodStack(r, DEFAULT_PALETTE, "$", NO_MONEY);
    r.buckets.forEach((_, b) => {
        expect(stack.net[b]).toBe(amountIn(r.totals[b], stack.commodity));
        const drawn = stack.series.reduce((sum, s) => sum + (s.values[b] ?? 0), 0);
        expect(drawn).toBeCloseTo(stack.net[b], 6);
        for (const shown of display) {
            const keys = new Set(under(segments, shown.row.account).map((s) => s.key));
            const charted = stack.entities.filter((e) => keys.has(e.key)).reduce((sum, e) => sum + e.values[b], 0);
            expect(charted).toBeCloseTo(amountIn(shown.row.values[b], stack.commodity), 6);
        }
    });
}

describe("UNIT periodStack — the chart agrees with the table", () => {
    it.each([
        ["the sample journal's cash flow", SAMPLE_CASH_FLOW],
        ["the sample journal's net worth", SAMPLE_NET_WORTH],
        ["a deeper cash flow with own postings, a collapsed chain and a second commodity", CASH_FLOW],
        ["a deeper net worth with own postings and a collapsed chain", NET_WORTH],
        ["two roots, one with its own postings", ROOTS],
    ])("%s", (_, r) => {
        assertAgreement(r);
    });

    it("stacks the sample cash flow's activities, and the effect of exchange rates, as the statement names them", () => {
        const stack = periodStack(SAMPLE_CASH_FLOW, DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.omitted).toEqual(["EUR"]);
        expect(stack.entities.map((e) => e.label)).toEqual(["Operating", "Investing", "Exchange rates"]);
    });

    it("stacks every sample net-worth row the table shows, assets then liabilities", () => {
        const stack = periodStack(SAMPLE_NET_WORTH, DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.label, e.side])).toEqual([
            ["assets:bank", "bank", "up"],
            ["assets:broker", "broker", "up"],
            ["assets:property", "property", "up"],
            ["assets:vehicles", "vehicles", "up"],
            ["liabilities:cc", "cc", "down"],
            ["liabilities:mortgage", "mortgage", "down"],
        ]);
    });
});

describe("UNIT stackSegments — the displayed tree's parts", () => {
    it("stacks the leaves, never a parent and its child together", () => {
        const segments = stackSegments(compressPeriodRows([dollars("assets", [300]), dollars("assets:bank", [100]), dollars("assets:broker", [200])]));
        expect(segments.map((s) => s.key)).toEqual(["assets:bank", "assets:broker"]);
    });

    it("draws a parent's own postings as a segment labelled like the parent, at its place", () => {
        const segments = stackSegments(compressPeriodRows(CASH_FLOW.rows));
        expect(segments.map((s) => [s.key, s.label])).toEqual([
            ["assets:bank (own)", "bank"],
            ["assets:bank:checking", "checking"],
            ["assets:bank:savings", "savings"],
            ["assets:bank:wise", "wise"],
            ["assets:broker:cash", "broker:cash"],
        ]);
        // 60 − 80 − (−30) = 10; the EUR is all wise's.
        expect(segments[0].values).toEqual([usd(10), usd(10), usd(0)]);
    });

    it("uses a collapsed chain's label, as the table does", () => {
        expect(compressPeriodRows(CASH_FLOW.rows).map((d) => d.label)).toContain("broker:cash");
        expect(stackSegments(compressPeriodRows(CASH_FLOW.rows)).map((s) => s.label)).toContain("broker:cash");
    });

    it("adds no own segment where the children explain the parent", () => {
        expect(stackSegments(compressPeriodRows(CASH_FLOW.rows)).some((s) => s.key === "assets (own)")).toBe(false);
    });

    it("carries the engine's side onto a leaf and onto an own segment", () => {
        const segments = stackSegments(compressPeriodRows(NET_WORTH.rows));
        expect(segments.map((s) => [s.key, s.kind])).toEqual([
            ["assets (own)", "asset"],
            ["assets:bank:checking", "asset"],
            ["assets:bank:savings", "asset"],
            ["assets:home", "asset"],
            ["liabilities:mortgage", "liability"],
        ]);
    });

    it("falls back to the full account only where two segments would read alike", () => {
        const rows = [
            dollars("assets", [30]),
            dollars("assets:bank", [10]),
            dollars("assets:bank:cash", [10]),
            dollars("assets:bank:other", [0]),
            dollars("assets:broker", [20]),
            dollars("assets:broker:cash", [15]),
            dollars("assets:broker:float", [5]),
        ];
        expect(stackSegments(compressPeriodRows(rows)).map((s) => s.label)).toEqual(["assets:bank:cash", "other", "assets:broker:cash", "float"]);
    });
});

describe("UNIT periodStack — sides", () => {
    it("places net-worth rows by the engine's kind, not by sign", () => {
        const rows = [
            dollars("assets", [-50, 100], "asset"),
            dollars("assets:checking", [-50, 100], "asset"), // overdrawn in the first bucket
            dollars("liabilities", [30, -200], "liability"),
            dollars("liabilities:cc", [30, -200], "liability"), // a refund in the first bucket
        ];
        const stack = periodStack(report(rows, [-20, -100]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.side])).toEqual([
            ["assets:checking", "up"],
            ["liabilities:cc", "down"],
        ]);
        // ... and the SIGN still decides where each bucket's segment is drawn:
        // the overdraft is a negative asset segment, the refund a positive
        // liability one.
        expect(stack.series.map((s) => [s.key, s.values])).toEqual([
            ["assets:checking|+", [0, 100]],
            ["assets:checking|-", [-50, 0]],
            ["liabilities:cc|+", [30, 0]],
            ["liabilities:cc|-", [0, -200]],
        ]);
    });

    it("places kind-less rows by the sign of their window total, in table order", () => {
        const rows = [dollars("assets:broker", [100, -400]), dollars("expenses:rent", [-300, -300]), dollars("income:salary", [500, 500])];
        const stack = periodStack(report(rows, [300, -200]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.side])).toEqual([
            ["assets:broker", "down"],
            ["expenses:rent", "down"],
            ["income:salary", "up"],
        ]);
    });

    it("places a mixed row by its sign too", () => {
        const stack = periodStack(report([dollars("assets", [-10], "mixed")], [-10], ["2026"]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities[0].side).toBe("down");
    });

    it("groups classified rows up side first, each in table order, while colours go biggest first", () => {
        const rows = [dollars("bank", [100], "asset"), dollars("cc", [-30], "liability"), dollars("house", [500], "asset")];
        const stack = periodStack(report(rows, [570], ["2026"]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([
            ["bank", DEFAULT_PALETTE.categorical[1]],
            ["house", DEFAULT_PALETTE.categorical[0]],
            ["cc", DEFAULT_PALETTE.categorical[2]],
        ]);
    });
});

describe("UNIT periodStack — splitting by sign", () => {
    it("gives an account that changes sign two uniformly signed halves sharing its colour", () => {
        const [plus, less] = splitBySign([{key: "a", label: "a", color: "#111", side: "up", values: [5, -3, 0, 2]}]);
        expect(plus).toEqual({key: "a|+", entity: "a", label: "a", color: "#111", values: [5, 0, 0, 2]});
        expect(less).toEqual({key: "a|-", entity: "a", label: "a", color: "#111", values: [0, -3, 0, 0]});
    });

    it("draws no empty half", () => {
        expect(splitBySign([{key: "a", label: "a", color: "#111", side: "up", values: [5, 1]}]).map((s) => s.key)).toEqual(["a|+"]);
    });

    it("splits a table account that changes sign into halves of one entity", () => {
        const stack = periodStack(CASH_FLOW, DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.series.filter((s) => s.entity === "assets:bank:savings").map((s) => s.values)).toEqual([
            [0, 30, 10],
            [-30, 0, 0],
        ]);
    });
});

describe("UNIT periodStack — every account, and its colour", () => {
    /**
     * `count` accounts, each bigger than the one before it in table order (so
     * table order is the WORST order to colour by); assets and liabilities
     * when `kinds`.
     */
    function wide(kinds: boolean, count = 11): PeriodReport {
        const kindOf = (i: number): PeriodRowKind | undefined => (kinds ? (i < 7 ? "asset" : "liability") : undefined);
        const leaves = Array.from({length: count}, (_, i) =>
            dollars(`${kindOf(i) === "liability" ? "liabilities" : "assets"}:a${String(i).padStart(2, "0")}`, [i + 1, -(i + 1)], kindOf(i))
        );
        const rootOf = (prefix: string, kind: PeriodRowKind | undefined) => {
            const kids = leaves.filter((r) => r.account.startsWith(prefix));
            const at = (b: number) => kids.reduce((s, r) => s + amountIn(r.values[b], "$"), 0);
            return dollars(prefix, [at(0), at(1)], kind);
        };
        const roots = kinds ? [rootOf("assets", "asset"), rootOf("liabilities", "liability")] : [rootOf("assets", undefined)];
        const rows = [...roots, ...leaves].sort((a, b) => (a.account < b.account ? -1 : 1));
        const net = (b: number) => roots.reduce((s, r) => s + amountIn(r.values[b], "$"), 0);
        return report(rows, [net(0), net(1)], ["2025", "2026"]);
    }

    it.each([
        ["a cash flow", false],
        ["a net worth", true],
    ])("folds nothing in %s: every table account past the palette is still its own entity", (_, kinds) => {
        const r = wide(kinds);
        const stack = periodStack(r, DEFAULT_PALETTE, "$", NO_MONEY);
        const leaves = compressPeriodRows(r.rows).filter((d) => d.indent > 0);
        expect(stack.entities.map((e) => e.label).sort()).toEqual(leaves.map((d) => d.label).sort());
        assertAgreement(r);
    });

    it.each([
        ["a cash flow", false],
        ["a net worth", true],
    ])("gives all eleven accounts their own slot, biggest first, and none `other`, in %s", (_, kinds) => {
        const r = wide(kinds);
        const byKey = new Map(periodStack(r, DEFAULT_PALETTE, "$", NO_MONEY).entities.map((e) => [e.key, e.color]));
        const inTableOrder = compressPeriodRows(r.rows)
            .filter((d) => d.indent > 0)
            .map((d) => byKey.get(d.row.account));
        expect(inTableOrder).toHaveLength(11);
        expect(new Set(inTableOrder).size).toBe(11);
        expect(inTableOrder).not.toContain(DEFAULT_PALETTE.other);
        // Each account is bigger than the one before it, so the LAST row gets slot 1.
        expect([...inTableOrder].reverse()).toEqual(DEFAULT_PALETTE.categorical.slice(0, 11));
    });

    it.each([
        ["a cash flow", false],
        ["a net worth", true],
    ])("uses every slot before grey, and only the smallest accounts past the palette go `other`, never cycling, in %s", (_, kinds) => {
        const count = SLOTS + 3;
        const r = wide(kinds, count);
        const byKey = new Map(periodStack(r, DEFAULT_PALETTE, "$", NO_MONEY).entities.map((e) => [e.key, e.color]));
        const inTableOrder = compressPeriodRows(r.rows)
            .filter((d) => d.indent > 0)
            .map((d) => byKey.get(d.row.account));
        // The three smallest (first in table order) are grey; the rest take every slot, biggest first.
        expect(inTableOrder.slice(0, 3)).toEqual(Array(3).fill(DEFAULT_PALETTE.other));
        expect(inTableOrder.slice(3).reverse()).toEqual(DEFAULT_PALETTE.categorical);
    });

    it("ranks by the largest |value| in any bucket, ties in table order", () => {
        expect(
            slotsBySize([
                [1, 2],
                [-5, 0],
                [0, 0.5],
                [5, 1],
                [2, -2],
            ])
        ).toEqual([2, 0, 4, 1, 3]);
    });

    it("keeps legend order and colour per account whatever the amounts", () => {
        const flipped: PeriodReport = {
            ...CASH_FLOW,
            rows: CASH_FLOW.rows.map((r) => ({...r, values: r.values.map(maNeg)})),
            totals: CASH_FLOW.totals.map(maNeg),
        };
        const colour = (r: PeriodReport) => periodStack(r, DEFAULT_PALETTE, "$", NO_MONEY).entities.map((e) => [e.key, e.color]);
        expect(colour(flipped)).toEqual(colour(CASH_FLOW));
    });

    it("keeps an account's colour identical in every bucket — one colour per entity, both halves", () => {
        const stack = periodStack(
            report([dollars("assets:bank", [100, -20, 300]), dollars("income:salary", [50, 50, 50])], [150, 30, 350]),
            DEFAULT_PALETTE,
            "$",
            NO_MONEY
        );
        const bank = stack.series.filter((s) => s.entity === "assets:bank");
        expect(bank).toHaveLength(2);
        expect(new Set(bank.map((s) => s.color)).size).toBe(1);
    });

    it("draws nothing for an account that is zero throughout, and spends no colour on it", () => {
        const stack = periodStack(report([dollars("assets:a", [0, 0]), dollars("assets:b", [5, 5])], [5, 5]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([["assets:b", DEFAULT_PALETTE.categorical[0]]]);
    });
});

describe("UNIT periodStack — pinned colours", () => {
    const pinned = (account: string, values: number[], pin: NonNullable<PeriodRow["pin"]>): PeriodRow => ({...dollars(account, values), pin});

    it("gives a pinned row its token's colour whatever its size, and `other` its grey", () => {
        // financing is the biggest by far: biggest-first would hand it slot 0.
        const rows = [
            pinned("Operating", [10, -5], "info"),
            pinned("Investing", [-20, 0], "secondary"),
            pinned("Financing", [900, 0], "accent"),
            pinned("Exchange rates", [1, 1], "other"),
        ];
        const stack = periodStack(report(rows, [891, -4]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([
            ["Operating", DEFAULT_PALETTE.theme.info],
            ["Investing", DEFAULT_PALETTE.theme.secondary],
            ["Financing", DEFAULT_PALETTE.theme.accent],
            ["Exchange rates", DEFAULT_PALETTE.other],
        ]);
    });

    it("colours unpinned rows biggest-first among themselves: a pin takes no slot", () => {
        const rows = [dollars("small", [1]), pinned("huge", [1000], "accent"), dollars("big", [50])];
        const stack = periodStack(report(rows, [1051], ["2026"]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([
            ["small", DEFAULT_PALETTE.categorical[1]],
            ["huge", DEFAULT_PALETTE.theme.accent],
            ["big", DEFAULT_PALETTE.categorical[0]],
        ]);
    });

    it("lets a parent's own segment inherit its row's pin", () => {
        const rows = [pinned("assets", [30], "info"), dollars("assets:bank", [10])];
        const stack = periodStack(report(rows, [30], ["2026"]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([
            ["assets (own)", DEFAULT_PALETTE.theme.info],
            ["assets:bank", DEFAULT_PALETTE.categorical[0]],
        ]);
    });

    it("uses the palette it is handed, so a theme switch recolours the pins", () => {
        const palette = {...DEFAULT_PALETTE, theme: {info: "#000001", secondary: "#000002", accent: "#000003"}};
        // The sample journal has no financing, and an exchange-rate effect.
        const stack = periodStack(SAMPLE_CASH_FLOW, palette, "$", NO_MONEY);
        expect(stack.entities.map((e) => [e.key, e.color])).toEqual([
            ["Operating", "#000001"],
            ["Investing", "#000002"],
            ["Exchange rates", palette.other],
        ]);
    });
});

describe("UNIT periodStack — commodity", () => {
    it("charts the commodity carrying the most figures, and names the rest", () => {
        const rows: PeriodRow[] = [row("assets:checking", [usd(10), usd(20), usd(30)]), row("assets:wise", [eur(5), new Map(), new Map()])];
        const r: PeriodReport = {buckets: ["a", "b", "c"], periods: periodsOf(["a", "b", "c"]), rows, totals: [both(10, 5), usd(20), usd(30)]};
        expect(stackCommodity(r, "X", NO_MONEY)).toEqual({commodity: "$", omitted: ["EUR"]});
        const stack = periodStack(r, DEFAULT_PALETTE, "X", NO_MONEY);
        // wise holds only EUR: nothing to draw, so no entity — the note names EUR.
        expect(stack.entities.map((e) => e.key)).toEqual(["assets:checking"]);
        expect(stack.net).toEqual([10, 20, 30]);
    });

    it("falls back when the report holds no commodity at all", () => {
        expect(stackCommodity({buckets: ["a"], periods: periodsOf(["a"]), rows: [], totals: [new Map()]}, "$", NO_MONEY)).toEqual({
            commodity: "$",
            omitted: [],
        });
    });

    // A rupee book whose dollar accounts post in every period: dollars carry
    // the most figures, but three accounts hold rupees to the dollars' two.
    // The parent `assets:bank` repeats its children's rupees and is not counted.
    const rupeeBook = (): PeriodReport => {
        const inr = (n: number): MixedAmount => new Map([["₹", dec(n * 100, 2)]]);
        const rows: PeriodRow[] = [
            row("assets:bank", [inr(400), inr(500), new Map()]),
            row("assets:bank:chase", [inr(400), new Map(), new Map()]),
            row("assets:bank:hdfc", [new Map(), inr(500), new Map()]),
            row("assets:broker", [usd(10), usd(20), usd(30)]),
            row("assets:cash", [usd(1), usd(2), usd(3)]),
            row("liabilities:card", [new Map(), inr(-50), new Map()]),
        ];
        return {buckets: ["a", "b", "c"], periods: periodsOf(["a", "b", "c"]), rows, totals: [usd(11), usd(22), usd(33)]};
    };

    it("leads with the money most accounts hold, not the most figures", () => {
        expect(stackCommodity(rupeeBook(), "X", new Set(["$", "₹"]))).toEqual({commodity: "₹", omitted: ["$"]});
    });

    it("draws the most figures when the engine names no money", () => {
        expect(stackCommodity(rupeeBook(), "X", NO_MONEY)).toEqual({commodity: "$", omitted: ["₹"]});
    });

    it("never leads with a share, however many accounts hold it", () => {
        const shares = (n: number): MixedAmount => new Map([["AAPL", dec(n, 0)]]);
        const rows: PeriodRow[] = [
            row("assets:broker:a", [shares(1)]),
            row("assets:broker:b", [shares(2)]),
            row("assets:broker:c", [shares(3)]),
            row("assets:cash", [usd(5)]),
        ];
        const r: PeriodReport = {buckets: ["a"], periods: periodsOf(["a"]), rows, totals: [both(5, 0)]};
        expect(stackCommodity(r, "X", new Set(["$"])).commodity).toBe("$");
    });
});

describe("UNIT periodStack — the net", () => {
    it("takes the net from the table's Net row, not from the parts", () => {
        const stack = periodStack(report([dollars("assets:a", [5, 5])], [7, 9]), DEFAULT_PALETTE, "$", NO_MONEY);
        expect(stack.net).toEqual([7, 9]);
    });
});
