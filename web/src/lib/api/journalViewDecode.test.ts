// The journal-view decoders: strict where a missing field would render as a
// quiet zero (cash balances, decimals), lenient per entry where a finding is
// advisory (diagnostics — a junk entry costs that one finding, never the badge).

import {describe, expect, it} from "vitest";
import {ApiShapeError} from "./client";
import {balanceSeriesWire} from "#lib/testing/balanceSeriesFixture.js";
import {
    decodeBalanceSeries,
    decodeCashBalances,
    decodeChart,
    decodeDiagnostics,
    decodeJournalLayout,
    decodeJournalSummary,
    decodeRow,
    decodeRowsPage,
    decodeRunningCell,
    decodeRunningInfo,
    decodeViewDec,
    decodeViewStyle,
} from "./journalViewDecode";

const STYLE = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};

describe("UNIT decodeViewDec / decodeViewStyle", () => {
    it("keeps every digit of a mantissa past 2^53", () => {
        expect(decodeViewDec({m: "-123456789012345678901", p: 3}, "x")).toEqual({m: -123456789012345678901n, p: 3});
    });

    it("refuses a numeric or non-integer mantissa and bad places", () => {
        expect(() => decodeViewDec({m: 5, p: 0}, "x")).toThrow(ApiShapeError);
        expect(() => decodeViewDec({m: "1.5", p: 0}, "x")).toThrow(ApiShapeError);
        expect(() => decodeViewDec({m: "1", p: -1}, "x")).toThrow(ApiShapeError);
        expect(() => decodeViewDec(null, "x")).toThrow(ApiShapeError);
    });

    it("decodes a style, including no grouping", () => {
        expect(decodeViewStyle(STYLE, "s")).toEqual({side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]});
        expect(decodeViewStyle({...STYLE, digitGroups: null}, "s").digitGroups).toBeNull();
        expect(() => decodeViewStyle({...STYLE, side: "X"}, "s")).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeCashBalances", () => {
    const summary = {
        commodity: "$",
        style: STYLE,
        cash: [{account: "assets:bank", qty: {m: "100", p: 2}, asOf: "2026-01-02", confirmed: true}],
        liabilities: [],
        totalCash: {m: "100", p: 2},
        totalLiabilities: {m: "0", p: 0},
        net: {m: "100", p: 2},
    };
    const body = {asOf: "2026-09-13", commodities: ["$"], summaries: [summary], guessedLongTerm: ["liabilities:mortgage"]};

    it("decodes the whole view", () => {
        const view = decodeCashBalances(body);
        expect(view.commodities).toEqual(["$"]);
        expect(view.summaries[0].cash[0]).toEqual({account: "assets:bank", qty: {m: 100n, p: 2}, asOf: "2026-01-02", confirmed: true});
        expect(view.guessedLongTerm).toEqual(["liabilities:mortgage"]);
    });

    it("refuses a missing total rather than reading it as zero", () => {
        const partial: Record<string, unknown> = {...summary};
        delete partial.net;
        expect(() => decodeCashBalances({...body, summaries: [partial]})).toThrow(ApiShapeError);
    });

    it("refuses summaries that do not line up with the commodities", () => {
        expect(() => decodeCashBalances({...body, commodities: ["$", "EUR"]})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeDiagnostics", () => {
    const pending = {
        txnIndex: 2,
        tindex: 3,
        date: "2025-01-05",
        description: "Grocery",
        rule: "pending",
        severity: "warning",
        message: "transaction is marked pending (!)",
    };
    const negative = {
        account: "assets:bank:checking",
        rule: "negative-cash",
        severity: "warning",
        message: "cash balance is negative: $ -5.00 as of 2025-01-17",
    };
    const envelope = (diagnostics: unknown[]): unknown => ({count: diagnostics.length, maxSeverity: "warning", diagnostics});

    it("maps a transaction finding to its 1-based tindex and keeps its date and description", () => {
        const {problems} = decodeDiagnostics(envelope([pending]));
        expect(problems).toEqual([{txnIndex: 3, date: "2025-01-05", description: "Grocery", rule: "pending", severity: "warning", message: pending.message}]);
    });

    it("keeps an account-anchored finding with a null txnIndex", () => {
        expect(decodeDiagnostics(envelope([negative])).problems).toEqual([{txnIndex: null, ...negative}]);
    });

    it("takes count and maxSeverity from the envelope, so a truncated list still drives the badge", () => {
        const payload = decodeDiagnostics({count: 21_429, maxSeverity: "error", diagnostics: []});
        expect(payload.count).toBe(21_429);
        expect(payload.maxSeverity).toBe("error");
        expect(payload.problems).toEqual([]);
    });

    it("refuses an envelope that is not the engine's", () => {
        expect(() => decodeDiagnostics({diagnostics: []})).toThrow(ApiShapeError);
        expect(() => decodeDiagnostics({count: 0, maxSeverity: "fatal", diagnostics: []})).toThrow(ApiShapeError);
        expect(() => decodeDiagnostics([])).toThrow(ApiShapeError);
    });

    it("skips junk entries but keeps the good ones around them", () => {
        const {problems} = decodeDiagnostics(
            envelope([
                pending,
                {...pending, severity: "critical"},
                {...pending, message: "  "},
                {...pending, rule: ""},
                {...pending, tindex: 0},
                {...pending, tindex: 1.5},
                // No anchor is not junk: a finding about a file line, kept.
                {rule: "x", severity: "info", message: "no anchor"},
                {...negative, account: "  "},
                null,
                3,
                negative,
            ])
        );
        expect(problems.map((p) => p.rule)).toEqual(["pending", "x", "negative-cash"]);
    });

    it("refuses a junk tindex rather than demoting it to an account anchor", () => {
        expect(decodeDiagnostics(envelope([{...negative, tindex: -4}])).problems).toEqual([]);
    });

    // hledger 2's refusals, an included CSV, an `assert` directive, a currency
    // tag: located by `file:line:` in the message, with no transaction or account.
    const strict = {rule: "strict-syntax", severity: "error", message: "books.journal:12: hledger 2 refuses `end apply account` with no block open"};

    it("keeps a finding about a file line, with no anchor at all", () => {
        const {problems} = decodeDiagnostics(envelope([strict]));
        expect(problems).toEqual([{txnIndex: null, ...strict}]);
        expect("account" in problems[0]).toBe(false);
    });

    it("refuses a junk account or a bare legacy txnIndex rather than demoting it to a file finding", () => {
        const junk = [
            {...strict, account: "  "},
            {...strict, account: 5},
            {...strict, account: null},
            {...strict, txnIndex: 2},
        ];
        expect(decodeDiagnostics(envelope(junk)).problems).toEqual([]);
    });

    it("never collapses a file finding into an account or transaction one with the same rule and message", () => {
        const {problems} = decodeDiagnostics(
            envelope([strict, {...strict}, {...strict, account: "null"}, {...strict, account: "f"}, {...strict, tindex: 7}, {...strict, account: "7"}])
        );
        expect(problems.map((p) => [p.txnIndex, p.account])).toEqual([
            [null, undefined],
            [null, "null"],
            [null, "f"],
            [7, undefined],
            [null, "7"],
        ]);
    });

    it("reads the hidden block, and defaults it for an engine without one", () => {
        const hidden = {count: 3, byTag: 2, byDate: 1, through: "2025-12-31", closedThrough: "2026-03-31"};
        expect(decodeDiagnostics({count: 0, maxSeverity: null, diagnostics: [], hidden}).hidden).toEqual(hidden);
        expect(decodeDiagnostics({count: 0, maxSeverity: null, diagnostics: []}).hidden).toEqual({
            count: 0,
            byTag: 0,
            byDate: 0,
            through: null,
            closedThrough: null,
        });
        // A junk field costs that field only.
        const junk = decodeDiagnostics({count: 0, maxSeverity: null, diagnostics: [], hidden: {count: -1, byTag: 2, through: "soon"}}).hidden;
        expect(junk).toEqual({count: 0, byTag: 2, byDate: 0, through: null, closedThrough: null});
    });

    it("keeps a hidden finding's reason and drops an unknown one", () => {
        const {problems} = decodeDiagnostics(
            envelope([
                {...pending, hidden: "date"},
                {...negative, hidden: "tag"},
                {...pending, tindex: 9, hidden: "whim"},
            ])
        );
        expect(problems.map((problem) => problem.hidden)).toEqual(["date", "tag", undefined]);
    });

    it("accepts a rule it has never heard of: the engine is the only producer", () => {
        expect(decodeDiagnostics(envelope([{...pending, rule: "brand-new"}])).problems).toHaveLength(1);
    });

    it("collapses exact duplicates (the drawer keys its rows on anchor + message)", () => {
        expect(decodeDiagnostics(envelope([pending, {...pending}, negative])).problems).toHaveLength(2);
    });
});

// ---------------------------------------------------------------------------
// Running balances
// ---------------------------------------------------------------------------

const wireUsd = (m: string): Record<string, unknown> => ({commodity: "$", qty: {m, p: 2}, style: STYLE});

const RUNNING = {
    change: wireUsd("-25000"),
    balance: wireUsd("1240000"),
    touches: true,
    postedOn: "2026-04-02",
    assertions: [
        {account: "assets:checking", op: "=", asserted: wireUsd("1240000"), ok: true},
        {account: "assets:checking:joint", op: "==*", asserted: wireUsd("500000"), calculated: wireUsd("475000"), ok: false},
    ],
};

describe("UNIT decodeRunningCell", () => {
    it("decodes change, balance, the posting date and both kinds of mark", () => {
        const cell = decodeRunningCell(RUNNING);
        expect(cell.change?.qty).toEqual({m: -25000n, p: 2});
        expect(cell.balance.qty).toEqual({m: 1240000n, p: 2});
        expect(cell.touches).toBe(true);
        expect(cell.postedOn).toBe("2026-04-02");
        expect(cell.assertions[0]).toMatchObject({account: "assets:checking", op: "=", ok: true, calculated: null});
        expect(cell.assertions[1].calculated?.qty).toEqual({m: 475000n, p: 2});
        expect(Object.isFrozen(cell)).toBe(true);
    });

    it("reads a carried row: no change, no posting date", () => {
        const cell = decodeRunningCell({change: null, balance: wireUsd("100"), touches: false, assertions: []});
        expect(cell.change).toBeNull();
        expect(cell.postedOn).toBeNull();
    });

    it("refuses a missing change rather than reading it as carried", () => {
        const rest: Record<string, unknown> = {...RUNNING};
        delete rest.change;
        expect(() => decodeRunningCell(rest)).toThrow(ApiShapeError);
    });

    it("refuses a missing balance, a non-boolean touches, a bad date, an unknown operator", () => {
        expect(() => decodeRunningCell({...RUNNING, balance: undefined})).toThrow(ApiShapeError);
        expect(() => decodeRunningCell({...RUNNING, touches: "yes"})).toThrow(ApiShapeError);
        expect(() => decodeRunningCell({...RUNNING, postedOn: "04/02/2026"})).toThrow(ApiShapeError);
        expect(() => decodeRunningCell({...RUNNING, assertions: [{...RUNNING.assertions[0], op: "~"}]})).toThrow(ApiShapeError);
        expect(() => decodeRunningCell({...RUNNING, assertions: null})).toThrow(ApiShapeError);
    });

    it("refuses a failure that does not say what it found", () => {
        const bare: Record<string, unknown> = {...RUNNING.assertions[1]};
        delete bare.calculated;
        expect(() => decodeRunningCell({...RUNNING, assertions: [bare]})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeRow running", () => {
    const row = {index: 7, date: "2026-03-28", status: "unmarked", description: "x", code: "", comment: "", tags: [], postings: [], flags: []};

    it("is null when the request pinned nothing", () => {
        expect(decodeRow(row).running).toBeNull();
    });

    it("is the decoded cell when present, and a bad one fails the row", () => {
        expect(decodeRow({...row, running: RUNNING}).running?.postedOn).toBe("2026-04-02");
        expect(() => decodeRow({...row, running: {...RUNNING, balance: null}})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeRow csv", () => {
    const row = {index: 7, date: "2026-03-28", status: "unmarked", description: "x", code: "", comment: "", tags: [], postings: [], flags: []};
    const csv = {file: "bank.csv", line: 3, rules: "bank.csv.rules"};

    it("is absent on an entry a journal file holds", () => {
        expect(decodeRow(row).txn.csv).toBeUndefined();
    });

    it("names the data, the row and the rules, and a bad one fails the row", () => {
        expect(decodeRow({...row, csv}).txn.csv).toEqual(csv);
        expect(() => decodeRow({...row, csv: {...csv, line: "3"}})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeRunningInfo", () => {
    const body = {
        generation: "g7",
        account: "assets:broker",
        commodities: [
            {commodity: "$", postings: 412},
            {commodity: "VTI", postings: 37},
        ],
        assertions: {
            $: [
                {tindex: 3, date: "2026-01-31", ok: true},
                {tindex: 812, date: "2026-03-31", ok: false},
            ],
            VTI: [],
        },
    };

    it("decodes commodities in the engine's order and the assertions per commodity", () => {
        const info = decodeRunningInfo(body);
        expect(info.commodities.map((c) => c.commodity)).toEqual(["$", "VTI"]);
        expect(info.assertions.$).toEqual([
            {tindex: 3, date: "2026-01-31", ok: true},
            {tindex: 812, date: "2026-03-31", ok: false},
        ]);
        expect(info.assertions.VTI).toEqual([]);
        expect(Object.isFrozen(info.assertions)).toBe(true);
    });

    it("refuses a malformed body", () => {
        expect(() => decodeRunningInfo({...body, generation: undefined})).toThrow(ApiShapeError);
        expect(() => decodeRunningInfo({...body, commodities: [{commodity: "$", postings: -1}]})).toThrow(ApiShapeError);
        expect(() => decodeRunningInfo({...body, assertions: []})).toThrow(ApiShapeError);
        expect(() => decodeRunningInfo({...body, assertions: {$: [{tindex: 0, date: "2026-01-31", ok: true}]}})).toThrow(ApiShapeError);
        expect(() => decodeRunningInfo({...body, assertions: {$: [{tindex: 3, date: "2026-01-31"}]}})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeBalanceSeries", () => {
    it("decodes the window, the points and a period's failures", () => {
        const series = decodeBalanceSeries(balanceSeriesWire());
        expect(series.account).toBe("assets:bank");
        expect(series.commodity).toBe("$");
        expect(series.interval).toBe("weekly");
        expect({from: series.from, to: series.to}).toEqual({from: "2026-01-01", to: "2026-02-03"});
        expect(series.style.precision).toBe(2);
        expect(series.points).toHaveLength(6);
        expect(series.points[0]).toEqual({bucket: "2026-W01", label: "W01 2026", end: "2026-01-04", balance: {m: 600_000n, p: 2}, tindex: 1, failures: []});
        const failure = series.points[4].failures[0];
        expect(failure).toEqual({
            tindex: 11,
            date: "2026-01-31",
            account: "assets:bank:checking",
            op: "=",
            asserted: {m: 30_000n, p: 2},
            calculated: {m: 22_025n, p: 2},
            expected: {m: 548_200n, p: 2},
        });
        // Omitted, not empty: no posting in the period means nothing to scroll to.
        expect(series.points[5].tindex).toBeNull();
        expect(Object.isFrozen(series.points)).toBe(true);
    });

    it("refuses a malformed body", () => {
        const wire = balanceSeriesWire();
        const points = wire.points as Record<string, unknown>[];
        const withPoint = (patch: Record<string, unknown>) => balanceSeriesWire({points: [{...points[0], ...patch}]});
        expect(() => decodeBalanceSeries({...wire, generation: undefined})).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries({...wire, interval: "fortnightly"})).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries({...wire, from: "2026-03-01"})).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries({...wire, to: "Feb 3"})).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries({...wire, points: {}})).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries(withPoint({balance: 6000}))).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries(withPoint({tindex: 0}))).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries(withPoint({end: undefined}))).toThrow(ApiShapeError);
        const failure = (points[4].failures as Record<string, unknown>[])[0];
        expect(() => decodeBalanceSeries(withPoint({failures: [{...failure, op: "~"}]}))).toThrow(ApiShapeError);
        // A failure must say what it found and where the line should be.
        expect(() => decodeBalanceSeries(withPoint({failures: [{...failure, calculated: undefined}]}))).toThrow(ApiShapeError);
        expect(() => decodeBalanceSeries(withPoint({failures: [{...failure, expected: undefined}]}))).toThrow(ApiShapeError);
    });
});

// A month of recognition entries as one row, and the
// entries `recognition=hide` left out — both additive.
describe("UNIT recognition rows", () => {
    const ROW = {
        index: 7,
        date: "2026-11-17",
        status: "unmarked",
        code: "",
        description: "Customer X Recognized",
        comment: "",
        tags: [],
        postings: [],
        flags: [],
    };
    const GROUP = {month: "2026-11", count: 37, totals: [{commodity: "$", quantity: {m: "4125000", p: 2}}], expanded: false};

    it("decodes a group row's month, count, totals and expansion", () => {
        const row = decodeRow({...ROW, recognitionGroup: GROUP});
        expect(row.recognitionGroup).toEqual({month: "2026-11", count: 37, totals: [{commodity: "$", quantity: {m: 4125000n, p: 2}}], expanded: false});
        expect(decodeRow(ROW).recognitionGroup).toBeUndefined();
    });

    it("refuses a malformed group rather than rendering a half row", () => {
        expect(() => decodeRow({...ROW, recognitionGroup: {...GROUP, month: "Nov"}})).toThrow(ApiShapeError);
        expect(() => decodeRow({...ROW, recognitionGroup: {...GROUP, count: 0}})).toThrow(ApiShapeError);
        expect(() => decodeRow({...ROW, recognitionGroup: {...GROUP, expanded: "no"}})).toThrow(ApiShapeError);
        expect(() => decodeRow({...ROW, recognitionGroup: {...GROUP, totals: [{commodity: "$", quantity: 5}]}})).toThrow(ApiShapeError);
    });

    it("reads recognitionHidden on rows and summary, absent as 0", () => {
        const page = {generation: "g", total: 1, offset: 0, rows: [ROW]};
        expect(decodeRowsPage(page).recognitionHidden).toBe(0);
        expect(decodeRowsPage({...page, recognitionHidden: 412}).recognitionHidden).toBe(412);
        expect(() => decodeRowsPage({...page, recognitionHidden: -1})).toThrow(ApiShapeError);
        const summary = {generation: "g", total: 1, visibleNet: [], commodities: [], perCommodity: [], maxDepth: 1, primary: null};
        expect(decodeJournalSummary(summary).recognitionHidden).toBe(0);
        expect(decodeJournalSummary({...summary, recognitionHidden: 3}).recognitionHidden).toBe(3);
    });

    it("reads the account the rows are a register of, absent as null", () => {
        const page = {generation: "g", total: 1, offset: 0, rows: [ROW]};
        expect(decodeRowsPage(page).registerOf).toBeNull();
        expect(decodeRowsPage({...page, registerOf: "assets:checking"}).registerOf).toBe("assets:checking");
        expect(() => decodeRowsPage({...page, registerOf: 1})).toThrow(ApiShapeError);
    });

    it("reads recognitionGrouped on the summary, absent as 0", () => {
        const summary = {generation: "g", total: 1, visibleNet: [], commodities: [], perCommodity: [], maxDepth: 1, primary: null};
        expect(decodeJournalSummary(summary).recognitionGrouped).toBe(0);
        expect(decodeJournalSummary({...summary, recognitionGrouped: 10}).recognitionGrouped).toBe(10);
        expect(() => decodeJournalSummary({...summary, recognitionGrouped: "10"})).toThrow(ApiShapeError);
    });

    it("reads the debit and credit totals, absent as none", () => {
        const summary = {generation: "g", total: 1, visibleNet: [], commodities: [], perCommodity: [], maxDepth: 1, primary: null};
        expect(decodeJournalSummary(summary).debitCredit).toEqual([]);
        const style = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
        const decoded = decodeJournalSummary({
            ...summary,
            debitCredit: [{commodity: "$", style, debit: {m: "125000", p: 2}, credit: {m: "25000", p: 2}}],
        }).debitCredit;
        expect(decoded).toHaveLength(1);
        expect(decoded[0].commodity).toBe("$");
        expect(decoded[0].debit).toEqual({m: 125000n, p: 2});
        expect(decoded[0].credit).toEqual({m: 25000n, p: 2});
        expect(() => decodeJournalSummary({...summary, debitCredit: [{commodity: "$", style, debit: 5, credit: {m: "0", p: 0}}]})).toThrow(ApiShapeError);
    });
});

describe("UNIT journal detail layout", () => {
    const ROW = {index: 3, date: "2026-02-27", status: "unmarked", code: "", description: "Payroll run", comment: "", tags: [], postings: [], flags: []};

    it("reads compact on a row, absent as false", () => {
        expect(decodeRow(ROW).compact).toBe(false);
        expect(decodeRow({...ROW, compact: true}).compact).toBe(true);
        expect(decodeRow({...ROW, compact: false}).compact).toBe(false);
        expect(() => decodeRow({...ROW, compact: "yes"})).toThrow(ApiShapeError);
    });

    it("reads compact on each half of a transfer row", () => {
        const half = (index: number, compact: boolean): Record<string, unknown> => ({...ROW, index, compact});
        const end = (index: number): Record<string, unknown> => ({index, account: null, label: null});
        const row = decodeRow({...ROW, compact: true, transfer: {matchId: "m1", halves: [half(3, true), half(4, false)], from: end(3), to: end(4)}});
        expect(row.compact).toBe(true);
        expect(row.transfer?.halves.map((h) => h.compact)).toEqual([true, false]);
    });

    it("decodes the runs as [lines, compact, count] tuples", () => {
        const layout = decodeJournalLayout({
            generation: "g7",
            total: 6,
            runs: [
                [6, false, 1],
                [2, true, 4],
                [0, true, 1],
            ],
        });
        expect(layout).toEqual({
            generation: "g7",
            total: 6,
            runs: [
                [6, false, 1],
                [2, true, 4],
                [0, true, 1],
            ],
        });
        expect(Object.isFrozen(layout.runs)).toBe(true);
        expect(decodeJournalLayout({generation: "g", total: 0, runs: []}).runs).toEqual([]);
    });

    it("refuses runs that would misplace rows", () => {
        const ok = {generation: "g", total: 2, runs: [[2, true, 2]]};
        expect(() => decodeJournalLayout({...ok, runs: [[2, true, 1]]})).toThrow(/runs count 1 rows, total is 2/);
        expect(() => decodeJournalLayout({...ok, runs: [[2, true]]})).toThrow(ApiShapeError);
        expect(() =>
            decodeJournalLayout({
                ...ok,
                runs: [
                    [2, true, 0],
                    [2, true, 2],
                ],
            })
        ).toThrow(ApiShapeError);
        expect(() => decodeJournalLayout({...ok, runs: [[-1, true, 2]]})).toThrow(ApiShapeError);
        expect(() => decodeJournalLayout({...ok, runs: [[1.5, true, 2]]})).toThrow(ApiShapeError);
        expect(() => decodeJournalLayout({...ok, runs: [[2, 1, 2]]})).toThrow(ApiShapeError);
        expect(() => decodeJournalLayout({...ok, total: -2, runs: []})).toThrow(ApiShapeError);
        expect(() => decodeJournalLayout({total: 2, runs: [[2, true, 2]]})).toThrow(ApiShapeError);
    });
});

describe("UNIT Home's commodity blocks", () => {
    const OPTIONS = {present: ["₹", "$", "POINTS"], showIn: ["₹", "$"], hasCosts: true};
    const META = {unpriced: ["POINTS"], fromCosts: [{commodity: "VTI", target: "$", date: "2026-05-01", price: {mantissa: "25000", places: 2}}]};
    const SUMMARY = {generation: "g", total: 1, visibleNet: [], commodities: [], perCommodity: [], maxDepth: 1, primary: null};
    const CASH = {asOf: "2026-06-30", commodities: [], summaries: [], guessedLongTerm: []};
    const CHART = {generation: "g", commodity: "₹", groups: [], pie: []};

    it("reads the Commodities control's block and meta on the summary and the cash view", () => {
        for (const view of [
            decodeJournalSummary({...SUMMARY, commodityOptions: OPTIONS, meta: META}),
            decodeCashBalances({...CASH, commodityOptions: OPTIONS, meta: META}),
        ]) {
            expect(view.commodityOptions).toEqual(OPTIONS);
            expect(view.meta?.unpriced).toEqual(["POINTS"]);
            expect(view.meta?.fromCosts[0]).toMatchObject({commodity: "VTI", target: "$", date: "2026-05-01"});
        }
        expect(decodeChart({...CHART, meta: META}).meta?.unpriced).toEqual(["POINTS"]);
    });

    it("reads an engine from before them as offering no choice", () => {
        expect("commodityOptions" in decodeJournalSummary(SUMMARY)).toBe(false);
        expect("meta" in decodeJournalSummary(SUMMARY)).toBe(false);
        expect("commodityOptions" in decodeCashBalances(CASH)).toBe(false);
        expect("meta" in decodeChart(CHART)).toBe(false);
    });

    it("refuses a block or meta that is there but malformed, rather than offering nothing", () => {
        expect(() => decodeJournalSummary({...SUMMARY, commodityOptions: {...OPTIONS, showIn: "₹"}})).toThrow(ApiShapeError);
        expect(() => decodeJournalSummary({...SUMMARY, meta: {fromCosts: []}})).toThrow(ApiShapeError);
        expect(() => decodeCashBalances({...CASH, commodityOptions: {present: ["$"], showIn: []}})).toThrow(ApiShapeError);
        expect(() => decodeChart({...CHART, meta: "none"})).toThrow(ApiShapeError);
    });
});

describe("UNIT decodeChart by payee or tag", () => {
    const CHART = {generation: "g", commodity: "$", groups: []};
    const bar = (name: string | null) => ({name, value: 2, formatted: "$2.00", transactions: 1});
    const BARS = {
        by: "tag:trip",
        total: {value: 6, formatted: "$6.00"},
        rows: [bar("Lisbon"), bar(null)],
        other: {count: 1, value: 2, formatted: "$2.00"},
        rest: [bar("")],
    };

    it("reads the bars, what is folded under them, and the tags on offer", () => {
        const chart = decodeChart({...CHART, bars: BARS, tags: ["trip"]});
        expect(chart).toMatchObject({pie: null, line: null, bars: BARS, tags: ["trip"]});
    });

    it("reads bars that all fit, and an engine from before there were any", () => {
        const all = {by: BARS.by, total: BARS.total, rows: BARS.rows};
        expect(decodeChart({...CHART, bars: all, tags: []}).bars).toMatchObject({other: null, rest: []});
        expect(decodeChart({...CHART, pie: []})).toMatchObject({bars: null, tags: []});
    });

    it("refuses a bar without its amount", () => {
        expect(() => decodeChart({...CHART, bars: {...BARS, rows: [{name: "Lisbon"}]}})).toThrow(ApiShapeError);
    });
});
