import {readFileSync} from "node:fs";
import {describe, expect, it} from "vitest";
import {CLASSIFIED_BALANCE_SHEET, GROUPED_BALANCE_SHEET, UNBALANCED_BALANCE_SHEET} from "#lib/testing/balanceSheetFixture.js";
import {
    BUDGETED_INCOME_STATEMENT,
    GROUPED_INCOME_STATEMENT,
    MULTI_STEP_INCOME_STATEMENT,
    OUTLINED_INCOME_STATEMENT,
    UNCOMPARED_INCOME_STATEMENT,
} from "#lib/testing/incomeStatementFixture.js";
import {FLOW_REPORT} from "#lib/testing/flowsFixture.js";
import {ApiShapeError} from "./client";
import {toNumber} from "#lib/domain/money.js";
import {periodsOf} from "#lib/reports/test-helpers.js";
import {
    decodeAccountReference,
    decodeAccountReport,
    decodeBalanceSheetColumns,
    decodeBalanceSheetReport,
    decodeBudgetGaps,
    decodeBudgetListing,
    decodeBudgetReport,
    decodeFlowReport,
    decodeHoldingsReport,
    decodeHoldingsSeries,
    decodeIncomeStatementReport,
    decodeInsightsReport,
    decodeJournalInfo,
    decodeOtherHoldingsReport,
    decodeCashFlowStatement,
    decodeDefaultChange,
    decodePeriodReport,
    decodePricesStatus,
    decodePricesUpdateResponse,
    decodeProjection,
    decodeProjectionIndex,
    decodeQbCommitResult,
    decodeRenderedEntry,
    decodeQbPreview,
    decodeQbProblemPage,
    decodeSourceExamples,
    decodeRulesDoc,
    decodeRulesIndex,
    decodeRulesPreview,
    decodeSaasReport,
    decodeScenario,
    decodeScenarioFile,
    decodeSectionedReport,
    decodeSubscriptionsReport,
} from "./nativeDecode";
import {cloneScenario, scenarioToWire} from "#lib/projections/scenarioModel.js";

// The native wire has no codegen: these decoders mirror 28 `Wire*` structs in
// crates/ledgeline-server/src/reports_api.rs BY HAND.
//
// So the primary samples here are not literals — they are the SAME committed
// response bodies the Rust side asserts against, `fixtures/native/v1/*.json`,
// produced by `just snapshot-native` and byte-checked by
// crates/ledgeline-server/tests/native_wire_golden.rs. Renaming a Rust field
// therefore breaks the Rust golden AND these decode assertions at once, instead
// of quietly rendering $0.00 in the SPA.
//
// Hand-written literals are kept ONLY for the cases fixtures/sample.journal
// cannot produce (a mantissa past Number.MAX_SAFE_INTEGER, a malformed mantissa,
// an unknown enum member, net worth's `meta.unpriced`, refused holdings totals,
// a budget goal of `{}`). Each says which.

const dec = (mantissa: number, places: number) => ({mantissa: String(mantissa), places});

/** A copy of `obj` with one key removed — for asserting a decoder NOTICES an absent field rather than defaulting it. */
function without<T extends object>(obj: T, key: keyof T): Partial<T> {
    const copy: Partial<T> = {...obj};
    delete copy[key];
    return copy;
}

function golden(name: string): unknown {
    return JSON.parse(readFileSync(new URL(`../../../../fixtures/native/v1/${name}.json`, import.meta.url), "utf8"));
}

/**
 * The import-rules goldens, which live in their OWN directory.
 *
 * They cannot join `fixtures/native/v1/`: that manifest is replayed against
 * `fixtures/sample.journal` and guarded by a rule that every pinned URI must fix
 * its own dates, and a rules response has no dates in it at all. These are
 * served over `fixtures/rules/tree/main.journal` and byte-checked by
 * `crates/ledgeline-server/tests/rules_endpoints.rs`, so a renamed Rust field
 * fails there and here at once — the same DRY-3 guard, one directory over.
 */
function rulesGolden(name: string): unknown {
    return JSON.parse(readFileSync(new URL(`../../../../fixtures/rules/golden/${name}.json`, import.meta.url), "utf8"));
}

describe("UNIT nativeDecode — SectionedReport over the balancesheet golden", () => {
    const raw = golden("balancesheet");

    it("decodes sections, rows, and exact Dec/MixedAmount, preserving asOf", () => {
        const report = decodeSectionedReport(raw);
        expect(report.asOf).toBe("2026-07-08");
        expect(report.from).toBeUndefined();
        expect(report.sections.map((s) => s.title)).toEqual(["Assets", "Liabilities"]);

        const assets = report.sections[0];
        expect(assets.rows[0]).toMatchObject({account: "assets", depth: 1});
        // {mantissa, places} → Dec {m: bigint, p: number}
        expect(assets.rows[0].inclusive.get("$")).toEqual({m: 6827856n, p: 2});
        expect(assets.rows[0].inclusive.get("AAPL")).toEqual({m: 195n, p: 1});
        // places 0 stays places 0, and a negative mantissa survives
        expect(assets.rows[0].inclusive.get("TSLA")).toEqual({m: -2n, p: 0});
        // This report is UNVALUED, so the home stays the unit it is written as —
        // which is exactly why the Other tab shows "1 HOME" beside a dollar value.
        expect(assets.rows[0].inclusive.get("HOME")).toEqual({m: 1n, p: 0});
        // a parent account's OWN amount is an empty object → an empty Map
        expect(assets.rows[0].own.size).toBe(0);
        expect(assets.rows[1]).toMatchObject({account: "assets:bank", depth: 2});
        expect(assets.total.get("$")).toEqual({m: 6827856n, p: 2});

        // $1,546.92 of credit card, plus the $336,000 mortgage that funds the home.
        expect(report.sections[1].total.get("$")).toEqual({m: 33754692n, p: 2});
        expect(report.grandTotal.get("$")).toEqual({m: -26926836n, p: 2});
    });

    it("carries from/to on a range report (the incomestatement golden)", () => {
        const report = decodeSectionedReport(golden("incomestatement"));
        expect(report.from).toBe("2026-01-01");
        expect(report.to).toBe("2026-07-08");
        expect(report.asOf).toBeUndefined();

        const revenues = report.sections[0];
        expect(revenues.title).toBe("Revenues");
        expect(revenues.total.get("$")).toEqual({m: 3401000n, p: 2});
        // a LEAF row carries a non-empty `own` — the field the balance sheet golden
        // only ever shows empty.
        expect(revenues.rows[2]).toMatchObject({account: "income:salary", depth: 2});
        expect(revenues.rows[2].own.get("$")).toEqual({m: 3396000n, p: 2});
        expect(report.grandTotal.get("EUR")).toEqual({m: -22875n, p: 2});
    });

    it("throws ApiShapeError when sections is missing", () => {
        expect(() => decodeSectionedReport({grandTotal: {}})).toThrow(ApiShapeError);
    });

    // Literal: no realistic journal produces this, but a computed marketValue can.
    it("decodes a mantissa far beyond the JS safe-integer range (the marketValue overflow fix)", () => {
        // 9625405560255625000 > Number.MAX_SAFE_INTEGER; string-encoded on the wire
        // so it round-trips exactly via BigInt (a JSON number would have lost it).
        const big = {
            sections: [{title: "X", rows: [{account: "a", depth: 1, own: {}, inclusive: {$: {mantissa: "9625405560255625000", places: 15}}}], total: {}}],
            grandTotal: {},
        };
        const report = decodeSectionedReport(big);
        expect(report.sections[0].rows[0].inclusive.get("$")).toEqual({m: 9625405560255625000n, p: 15});
    });

    it("rejects a non-integer mantissa string", () => {
        const bad = {sections: [], grandTotal: {$: {mantissa: "1.5", places: 2}}};
        expect(() => decodeSectionedReport(bad)).toThrow(/not an integer/);
    });

    it("rejects a negative places value", () => {
        const bad = {sections: [], grandTotal: {$: {mantissa: "100", places: -1}}};
        expect(() => decodeSectionedReport(bad)).toThrow(/invalid places/);
    });
});

// The grouped balance sheet. Sourced from a hand-written literal
// rather than `fixtures/native/v1/`, because the endpoint it mirrors is being
// built in parallel — `balanceSheetFixture.ts` says what has to happen to this
// suite the moment `just snapshot-native` can produce the real bytes.
describe("UNIT nativeDecode — BalanceSheetReport (grouped)", () => {
    const report = decodeBalanceSheetReport(GROUPED_BALANCE_SHEET);

    it("tags the report so it can be told apart from a SectionedReport", () => {
        // Both carry a `sections` array. `kind` is added by the decoder, never
        // sent — it is the whole reason the page can pick the right renderer
        // and the right workbook builder (FE-1, one shape further on).
        expect(report.kind).toBe("balanceSheet");
        expect((GROUPED_BALANCE_SHEET as Record<string, unknown>).kind).toBeUndefined();
    });

    it("decodes the three sections in order with their kinds and totals", () => {
        expect(report.sections.map((s) => s.kind)).toEqual(["assets", "liabilities", "equity"]);
        expect(report.sections.map((s) => s.title)).toEqual(["Assets", "Liabilities", "Equity"]);
        expect(report.asOf).toBe("2026-07-08");
        expect(report.base).toBe("$");
        expect(report.value).toBe("market");

        // Assets at market, full engine precision — $59,612.615, not a rounded $59,612.62.
        expect(report.sections[0].total.get("$")).toEqual({m: 59612615n, p: 3});
        expect(report.sections[0].total.get("GLD")).toEqual({m: 5n, p: 0});
        expect(report.sections[0].total.get("TSLA")).toEqual({m: -2n, p: 0});
        expect(report.sections[1].total.get("$")).toEqual({m: 53115n, p: 2});
    });

    it("decodes groups with their resolution source and outline rows", () => {
        const [cash, investments] = report.sections[0].groups;
        expect([cash.name, cash.source]).toEqual(["Cash and cash equivalents", "type"]);
        expect(cash.total.get("$")).toEqual({m: 4245024n, p: 2});
        expect(cash.rows.map((r) => [r.kind, r.label, r.account, r.level])).toEqual([
            ["account", "Checking", "assets:bank:checking", 0],
            ["account", "Savings", "assets:bank:savings", 0],
            ["account", "Eur", "assets:bank:wise:eur", 0],
        ]);
        expect(cash.rows[0].amount.get("$")).toEqual({m: 2829281n, p: 2});
        expect(investments.source).toBe("commodity");
    });

    it("refuses an outline row with an unknown kind or no level", () => {
        const broken = (patch: Record<string, unknown>): unknown => {
            const raw = JSON.parse(JSON.stringify(GROUPED_BALANCE_SHEET)) as {sections: {groups: {rows: Record<string, unknown>[]}[]}[]};
            Object.assign(raw.sections[0].groups[0].rows[0], patch);
            return raw;
        };
        expect(() => decodeBalanceSheetReport(broken({kind: "subtotal"}))).toThrow(/kind/);
        expect(() => decodeBalanceSheetReport(broken({level: undefined}))).toThrow(/level/);
        expect(() => decodeBalanceSheetReport(broken({amount: undefined}))).toThrow(/amount/);
    });

    // The current/non-current axis. `term` and `subsections` are both DEMANDED
    // even though their untagged values (null and []) are the common case: the
    // two fields describe an absence, so an absent field renders as the very
    // thing a present one would say, and nothing downstream could tell.
    describe("current / non-current bands", () => {
        it("reads an untagged journal as classified-by-nothing, explicitly", () => {
            expect(report.sections.map((s) => s.subsections)).toEqual([[], [], []]);
            expect(report.sections.flatMap((s) => s.groups).every((g) => g.term === null)).toBe(true);
        });

        it("decodes the bands with their term, prose and subtotal", () => {
            const classified = decodeBalanceSheetReport(CLASSIFIED_BALANCE_SHEET);
            const [assets, liabilities, equity] = classified.sections;

            expect(assets.subsections.map((s) => [s.term, s.heading, s.label])).toEqual([
                ["current", "Current", "Total current assets"],
                ["noncurrent", "Non-current", "Total non-current assets"],
            ]);
            expect(assets.subsections[0].total.get("$")).toEqual({m: 6250000n, p: 2});
            expect(assets.groups.map((g) => g.term)).toEqual(["current", "current", "noncurrent", "noncurrent"]);
            // The prose is the ENGINE's, per section — "assets" and "liabilities"
            // are not interchangeable in a subtotal label, and nothing on this
            // side may compose one.
            expect(liabilities.subsections.map((s) => s.label)).toEqual(["Total current liabilities", "Total non-current liabilities"]);
            // Equity is never split, so it arrives banded by nothing even here.
            expect(equity.subsections).toEqual([]);
            expect(equity.groups.every((g) => g.term === null)).toBe(true);
        });

        it("freezes the bands with the rest of the tree", () => {
            const classified = decodeBalanceSheetReport(CLASSIFIED_BALANCE_SHEET);
            expect(Object.isFrozen(classified.sections[0].subsections)).toBe(true);
            expect(Object.isFrozen(classified.sections[0].subsections[0])).toBe(true);
        });

        it("throws when a section omits `subsections` rather than reading it as unclassified", () => {
            const patch = {sections: [{kind: "assets", title: "X", groups: [], total: {}}]};
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), ...patch})).toThrow(ApiShapeError);
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), ...patch})).toThrow(/missing title\/groups\/subsections/);
        });

        it("throws when a group omits `term` — null is how 'unclassified' is said", () => {
            const patch = {sections: [{kind: "assets", title: "X", groups: [{name: "G", source: "segment", rows: [], total: {}}], subsections: [], total: {}}]};
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), ...patch})).toThrow(
                /term: expected one of current\/noncurrent or null/
            );
        });

        it.each([
            ["a group's term", {groups: [{name: "G", source: "segment", term: "shortish", rows: [], total: {}}], subsections: []}],
            ["a band's term", {groups: [], subsections: [{term: "later", heading: "Later", label: "Total later assets", total: {}}]}],
        ])("throws on an unknown %s rather than guessing one", (_what, section) => {
            const patch = {sections: [{kind: "assets", title: "X", total: {}, ...section}]};
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), ...patch})).toThrow(ApiShapeError);
        });

        it("throws when a band omits the prose it exists to carry", () => {
            const patch = {sections: [{kind: "assets", title: "X", groups: [], subsections: [{term: "current", heading: "Current", total: {}}], total: {}}]};
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), ...patch})).toThrow(/missing heading\/label/);
        });
    });

    it("keeps a computed group's empty row list as a fact, not as missing data", () => {
        const retained = report.sections[2].groups.find((g) => g.name === "Retained earnings");
        expect(retained?.source).toBe("computed");
        expect(retained?.rows).toEqual([]);
        expect(retained?.total.get("EUR")).toEqual({m: -93325n, p: 2});
    });

    it("decodes netWorth, an empty check, and the unpriced list", () => {
        expect(report.netWorth.get("$")).toEqual({m: 59081465n, p: 3});
        expect(report.check.size).toBe(0); // `{}` — the journal balances
        expect(report.balanced).toBe(true);
        expect(report.meta?.unpriced).toEqual(["GLD", "TSLA"]);
    });

    it("carries `balanced` through independently of `check`", () => {
        // Two different facts, and the client may not infer either from the
        // other: a journal holding fractional lots leaves unavoidable sub-cent
        // dust in `check` and is still balanced (the engine decides that from
        // the precisions the journal writes, which the client cannot see).
        const dusty = decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), check: {$: {mantissa: "22797", places: 7}}, balanced: true});
        expect(dusty.check.get("$")).toEqual({m: 22797n, p: 7});
        expect(dusty.balanced).toBe(true);
        expect(decodeBalanceSheetReport(UNBALANCED_BALANCE_SHEET).balanced).toBe(false);
    });

    it("freezes the whole tree, as every other decoder does", () => {
        expect(Object.isFrozen(report)).toBe(true);
        expect(Object.isFrozen(report.sections)).toBe(true);
        expect(Object.isFrozen(report.sections[0])).toBe(true);
        expect(Object.isFrozen(report.sections[0].groups[0])).toBe(true);
        expect(Object.isFrozen(report.sections[0].groups[0].rows[0])).toBe(true);
    });

    it("decodes a non-zero check at sub-cent precision", () => {
        // Half a cent: invisible at the 2-decimal display cap, so this is exactly
        // the imbalance a check computed from rendered strings would miss.
        const unbalanced = decodeBalanceSheetReport(UNBALANCED_BALANCE_SHEET);
        expect(unbalanced.check.get("$")).toEqual({m: 5n, p: 3});
    });

    it("keeps a null base as null rather than inventing a commodity", () => {
        const noBase = decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), base: null});
        expect(noBase.base).toBeNull();
    });

    describe("refuses a body it cannot trust", () => {
        const mutate = (patch: Record<string, unknown>): unknown => ({...(GROUPED_BALANCE_SHEET as object), ...patch});
        const without = (key: string): unknown => {
            const copy = {...(GROUPED_BALANCE_SHEET as Record<string, unknown>)};
            delete copy[key];
            return copy;
        };

        // `base` is `Option<Commodity>` with no `skip_serializing_if`, so the
        // key is ALWAYS on the wire and `null` is the real "no base commodity"
        // answer. An absent key must throw rather than collapse into it —
        // under version skew a renamed `base` would otherwise silently render
        // the no-base presentation, exactly the loss `term`/`check`/`balanced`
        // all throw on (see decodeNullableStr).
        it("throws when `base` is absent — null is how 'no base commodity' is said", () => {
            expect(() => decodeBalanceSheetReport(without("base"))).toThrow(ApiShapeError);
            expect(() => decodeBalanceSheetReport(without("base"))).toThrow(/base: expected a string or null, got nothing/);
        });

        it("throws when `base` is present but is not a string or null", () => {
            expect(() => decodeBalanceSheetReport(mutate({base: 7}))).toThrow(/base: expected a string or null/);
        });

        // A MISSING check must never read as "balanced" — that is the single
        // wrong answer this field is capable of giving (DRY-3).
        it("throws when `check` is absent instead of defaulting to balanced", () => {
            expect(() => decodeBalanceSheetReport(without("check"))).toThrow(ApiShapeError);
            expect(() => decodeBalanceSheetReport(without("check"))).toThrow(/check: missing amount/);
        });

        it("throws when `netWorth` is absent", () => {
            expect(() => decodeBalanceSheetReport(without("netWorth"))).toThrow(/netWorth: missing amount/);
        });

        // Same reasoning as `check`, one step further along: `balanced` is the
        // field every consumer renders its verdict from, so a missing one may
        // not silently become `true`.
        it("throws when `balanced` is absent or is not a boolean", () => {
            expect(() => decodeBalanceSheetReport(without("balanced"))).toThrow(ApiShapeError);
            expect(() => decodeBalanceSheetReport(without("balanced"))).toThrow(/balanced: expected a boolean/);
            expect(() => decodeBalanceSheetReport(mutate({balanced: "yes"}))).toThrow(/balanced: expected a boolean/);
        });

        it.each([
            ["section kind", {sections: [{kind: "profits", title: "X", groups: [], subsections: [], total: {}}]}],
            [
                "group source",
                {sections: [{kind: "assets", title: "X", groups: [{name: "G", source: "vibes", term: null, rows: [], total: {}}], subsections: [], total: {}}]},
            ],
            ["valuation", {value: "guessed"}],
        ])("throws on an unknown %s rather than guessing one", (_what, patch) => {
            expect(() => decodeBalanceSheetReport(mutate(patch))).toThrow(ApiShapeError);
        });

        it("throws when a group omits `rows` — absent and empty are different facts", () => {
            const patch = {
                sections: [{kind: "assets", title: "X", groups: [{name: "G", source: "computed", term: null, total: {}}], subsections: [], total: {}}],
            };
            expect(() => decodeBalanceSheetReport(mutate(patch))).toThrow(/missing name\/rows/);
        });

        it("throws when asOf or sections are missing", () => {
            expect(() => decodeBalanceSheetReport({sections: []})).toThrow(/expected asOf and a sections array/);
            expect(() => decodeBalanceSheetReport({asOf: "2026-07-08"})).toThrow(/expected asOf and a sections array/);
        });
    });
});

// The grouped income statement. Sourced from hand-written literals
// rather than `fixtures/native/v1/`, because the endpoint it mirrors is being
// built in parallel — `incomeStatementFixture.ts` says what has to happen to
// this suite the moment `just snapshot-native` can produce the real bytes.
describe("UNIT nativeDecode — IncomeStatementReport (grouped)", () => {
    const report = decodeIncomeStatementReport(GROUPED_INCOME_STATEMENT);

    it("tags the report so it can be told apart from the other two `sections` shapes", () => {
        // SectionedReport, BalanceSheetReport and this all carry a `sections`
        // array. `kind` is added by the decoder, never sent — it is the whole
        // reason the page can pick the right renderer and the right workbook
        // builder (FE-1, two shapes further on).
        expect(report.kind).toBe("incomeStatement");
        expect((GROUPED_INCOME_STATEMENT as Record<string, unknown>).kind).toBeUndefined();
    });

    it("decodes the sections in ladder order with their kinds, titles and totals", () => {
        expect(report.sections.map((s) => s.kind)).toEqual(["revenue", "opex"]);
        expect(report.sections.map((s) => s.title)).toEqual(["Revenue", "Expenses"]);
        expect([report.from, report.to]).toEqual(["2026-01-01", "2026-07-08"]);
        expect(report.base).toBe("$");
        expect(report.value).toBe("market");
        expect(report.multiStep).toBe(false);

        // hledger 1.52, `is -V -b 2026-01-01 -e 2026-07-09`.
        expect(report.sections[0].total.current.get("$")).toEqual({m: 3401000n, p: 2});
        expect(report.sections[1].total.current.get("$")).toEqual({m: 2882479n, p: 2});
        expect(report.netIncome.current.get("$")).toEqual({m: 518521n, p: 2});
    });

    it("decodes the prior window and every figure inside it", () => {
        // The immediately preceding window of EQUAL length: 2026-01-01 minus one
        // day, less the 188-day span.
        expect(report.prior).toEqual({from: "2025-06-26", to: "2025-12-31"});
        expect(report.sections[0].total.prior?.get("$")).toEqual({m: 3939750n, p: 2});
        expect(report.netIncome.prior?.get("$")).toEqual({m: 1040297n, p: 2});
    });

    it("decodes groups with their resolution source and member rows", () => {
        // Groups arrive sorted by name, so Dividends precedes Salary — which is
        // NOT the order `hledger is` prints them in.
        const [dividends, salary] = report.sections[0].groups;
        expect([salary.name, salary.source]).toEqual(["Salary", "segment"]);
        expect(salary.total.current.get("$")).toEqual({m: 3396000n, p: 2});
        expect(salary.rows.map((r) => r.account)).toEqual(["income:salary"]);
        expect(salary.rows[0].depth).toBe(2);
        expect(dividends.name).toBe("Dividends");
    });

    it("keeps a line that exists in only one period, with an EXPLICIT empty amount on the other side", () => {
        // `expenses:unknown` had no postings in the prior window. The engine joins
        // over the union of keys precisely so the group does not disappear, and
        // `{}` is how "nothing here" arrives — never a missing key, which would
        // be indistinguishable from a renamed field.
        const unknown = report.sections[1].groups.find((g) => g.name === "Unknown");
        expect(unknown?.total.current.get("$")).toEqual({m: 7500n, p: 2});
        expect(unknown?.total.prior).toEqual(new Map());
        expect(unknown?.total.prior).not.toBeUndefined();
    });

    it("decodes the ladder, attached to the sections it follows", () => {
        const multi = decodeIncomeStatementReport(MULTI_STEP_INCOME_STATEMENT);

        expect(multi.multiStep).toBe(true);
        expect(multi.sections.map((s) => s.kind)).toEqual(["revenue", "cogs", "opex", "depreciation", "other", "interest", "tax"]);
        expect(multi.sections.map((s) => s.trailing.map((t) => t.kind))).toEqual([
            [],
            ["grossProfit"],
            ["ebitda"],
            ["operatingIncome"],
            [],
            ["pretaxIncome"],
            [],
        ]);
        expect(multi.sections[1].trailing[0].label).toBe("Gross profit");
        expect(multi.sections[1].trailing[0].total.current.get("$")).toEqual({m: 51740000n, p: 2});
        // `other` is the one section allowed to be negative — it is a net
        // contribution to income, not a magnitude.
        expect(multi.sections[4].total.current.get("$")).toEqual({m: -1500000n, p: 2});
    });

    it("carries a `tag`-sourced group, which is how two unrelated accounts share a line", () => {
        const multi = decodeIncomeStatementReport(MULTI_STEP_INCOME_STATEMENT);
        const cloud = multi.sections[1].groups[0];

        expect([cloud.name, cloud.source]).toEqual(["Cloud infrastructure", "tag"]);
        expect(cloud.rows.map((r) => r.account)).toEqual(["cogs:cdn", "cogs:hosting"]);
    });

    it("omits `prior` entirely — never nulls it, never zeroes it — when not comparing", () => {
        const uncompared = decodeIncomeStatementReport(UNCOMPARED_INCOME_STATEMENT);

        expect(uncompared.prior).toBeNull();
        expect(uncompared.netIncome.prior).toBeUndefined();
        expect(uncompared.sections[0].total.prior).toBeUndefined();
        expect(uncompared.sections[0].groups[0].rows[0].amounts.prior).toBeUndefined();
        // A zero would be a claim about a period that was never computed.
        expect(uncompared.sections[0].total.current.get("$")).toEqual({m: 3401000n, p: 2});
    });

    it("freezes the whole tree, as every other decoder does", () => {
        expect(Object.isFrozen(report)).toBe(true);
        expect(Object.isFrozen(report.sections)).toBe(true);
        expect(Object.isFrozen(report.sections[0])).toBe(true);
        expect(Object.isFrozen(report.sections[0].groups[0])).toBe(true);
        expect(Object.isFrozen(report.sections[0].groups[0].rows[0])).toBe(true);
        expect(Object.isFrozen(report.sections[0].groups[0].rows[0].amounts)).toBe(true);
        expect(Object.isFrozen(report.prior)).toBe(true);
    });

    it("keeps a null base as null rather than inventing a commodity", () => {
        expect(decodeIncomeStatementReport({...(GROUPED_INCOME_STATEMENT as object), base: null}).base).toBeNull();
    });

    describe("refuses a body it cannot trust", () => {
        const mutate = (patch: Record<string, unknown>): unknown => ({...(GROUPED_INCOME_STATEMENT as object), ...patch});
        const without = (key: string): unknown => {
            const copy = {...(GROUPED_INCOME_STATEMENT as Record<string, unknown>)};
            delete copy[key];
            return copy;
        };
        /** The comparing fixture's first section, with one field patched. */
        const section = (patch: Record<string, unknown>): unknown =>
            mutate({sections: [{...((GROUPED_INCOME_STATEMENT as {sections: object[]}).sections[0] as object), ...patch}]});

        it("throws when a figure is absent instead of decoding it to $0.00", () => {
            expect(() => decodeIncomeStatementReport(without("netIncome"))).toThrow(ApiShapeError);
            expect(() => decodeIncomeStatementReport(without("netIncome"))).toThrow(/netIncome: missing amounts/);
            expect(() => decodeIncomeStatementReport(mutate({netIncome: {}}))).toThrow(/netIncome current: missing amount/);
        });

        // The cross-check that turns an optional key into a checked one. A
        // renamed `prior` field would otherwise just stop rendering the column,
        // which reads as "this report has no comparison" rather than as a bug.
        it("throws when the report says it compares but a figure carries no prior", () => {
            const noPrior = section({total: {current: {$: {mantissa: "3401000", places: 2}}}});
            expect(() => decodeIncomeStatementReport(noPrior)).toThrow(/prior: missing amount/);
        });

        it("throws when a figure carries a prior the report has no window for", () => {
            // There would be no dates to label the column with, so the figure
            // cannot be rendered and must not be silently held.
            const stray = {...(UNCOMPARED_INCOME_STATEMENT as object), netIncome: {current: {}, prior: {$: {mantissa: "1", places: 2}}}};
            expect(() => decodeIncomeStatementReport(stray)).toThrow(/no prior period/);
        });

        it("tolerates a null prior as absent, which is what serde emits for a bare Option", () => {
            const nulled = {...(UNCOMPARED_INCOME_STATEMENT as object), prior: null, netIncome: {current: {}, prior: null}};
            expect(decodeIncomeStatementReport(nulled).prior).toBeNull();
            expect(decodeIncomeStatementReport(nulled).netIncome.prior).toBeUndefined();
        });

        // Same strictness as the balance sheet's `base`, and for the same
        // reason: the Rust struct always sends the key, and null already says
        // "no base commodity" explicitly.
        it("throws when `base` is absent — null is how 'no base commodity' is said", () => {
            expect(() => decodeIncomeStatementReport(without("base"))).toThrow(ApiShapeError);
            expect(() => decodeIncomeStatementReport(without("base"))).toThrow(/base: expected a string or null, got nothing/);
            expect(() => decodeIncomeStatementReport(mutate({base: 7}))).toThrow(/base: expected a string or null/);
        });

        it("throws when `multiStep` is absent or is not a boolean", () => {
            // It decides whether `opex` reads "Expenses" or "Operating expenses",
            // so a missing one may not silently relabel a box.
            expect(() => decodeIncomeStatementReport(without("multiStep"))).toThrow(/multiStep: expected a boolean/);
            expect(() => decodeIncomeStatementReport(mutate({multiStep: "yes"}))).toThrow(/multiStep: expected a boolean/);
        });

        it.each([
            ["section kind", {sections: [{kind: "profits", title: "X", groups: [], total: {current: {}, prior: {}}, trailing: []}]}],
            [
                "group source",
                {
                    sections: [
                        {
                            kind: "revenue",
                            title: "X",
                            groups: [{name: "G", source: "vibes", rows: [], total: {current: {}, prior: {}}}],
                            total: {current: {}, prior: {}},
                            trailing: [],
                        },
                    ],
                },
            ],
            [
                "subtotal kind",
                {
                    sections: [
                        {
                            kind: "revenue",
                            title: "X",
                            groups: [],
                            total: {current: {}, prior: {}},
                            trailing: [{kind: "vibes", label: "L", total: {current: {}, prior: {}}}],
                        },
                    ],
                },
            ],
            ["valuation", {value: "guessed"}],
        ])("throws on an unknown %s rather than guessing one", (_what, patch) => {
            expect(() => decodeIncomeStatementReport(mutate(patch))).toThrow(ApiShapeError);
        });

        it("throws when a section omits `trailing` — an empty ladder is a computed answer", () => {
            const patch = {sections: [{kind: "revenue", title: "X", groups: [], total: {current: {}, prior: {}}}]};
            expect(() => decodeIncomeStatementReport(mutate(patch))).toThrow(/missing title\/groups\/trailing/);
        });

        it("throws when a group omits `rows` — absent and empty are different facts", () => {
            const patch = {
                sections: [
                    {
                        kind: "revenue",
                        title: "X",
                        groups: [{name: "G", source: "segment", total: {current: {}, prior: {}}}],
                        total: {current: {}, prior: {}},
                        trailing: [],
                    },
                ],
            };
            expect(() => decodeIncomeStatementReport(mutate(patch))).toThrow(/missing name\/rows/);
        });

        it("throws when a prior window is half-written", () => {
            expect(() => decodeIncomeStatementReport(mutate({prior: {from: "2025-06-26"}}))).toThrow(/expected \{from, to\} ISO dates/);
        });

        it("throws when from, to or sections are missing", () => {
            expect(() => decodeIncomeStatementReport({to: "2026-07-08", sections: []})).toThrow(/expected from, to and a sections array/);
            expect(() => decodeIncomeStatementReport({from: "2026-01-01", to: "2026-07-08"})).toThrow(/expected from, to and a sections array/);
        });

        it("throws when a Total-mode figure carries bucket values the report has no buckets for", () => {
            const stray = {...(UNCOMPARED_INCOME_STATEMENT as object), netIncome: {current: {}, values: [{}]}};
            expect(() => decodeIncomeStatementReport(stray)).toThrow(/no buckets/);
        });
    });
});

// Interval mode, over the engine's own bytes for
// `?from=2026-01-01&to=2026-07-08&interval=monthly&compare=none`.
describe("UNIT nativeDecode — IncomeStatementReport (interval mode)", () => {
    const raw = golden("incomestatement-grouped-monthly") as Record<string, unknown>;
    const report = decodeIncomeStatementReport(raw);

    it("decodes the buckets, clamped to the range, and no prior window", () => {
        expect(report.buckets).toHaveLength(7);
        expect(report.buckets?.[0]).toEqual({key: "2026-01", label: "Jan 2026", from: "2026-01-01", to: "2026-01-31"});
        expect(report.buckets?.at(-1)).toEqual({key: "2026-07", label: "Jul 2026", from: "2026-07-01", to: "2026-07-08"});
        expect(report.prior).toBeNull();
    });

    it("gives every figure one value per bucket, with `current` as their Total", () => {
        const net = report.netIncome;
        expect(net.values).toHaveLength(7);
        expect(net.prior).toBeUndefined();
        // $5,187.4975 — the same net income the Total statement reports in $,
        // because each posting is valued at its own date either way
        // (`hledger is -X '$' --value=then --infer-market-prices`).
        expect(net.current.get("$")).toEqual({m: 51874975n, p: 4});
        expect(report.sections[0].groups[0].rows[0].amounts.values).toHaveLength(7);
    });

    it("leaves a Total-mode report's buckets null", () => {
        expect(decodeIncomeStatementReport(golden("incomestatement-grouped")).buckets).toBeNull();
    });

    it("throws when a figure has the wrong number of bucket values", () => {
        // A short array would silently shift every column after the gap.
        const short = {...raw, netIncome: {current: {}, values: [{}]}};
        expect(() => decodeIncomeStatementReport(short)).toThrow(/netIncome values: expected 7 bucket figures/);
        const missing = {...raw, netIncome: {current: {}}};
        expect(() => decodeIncomeStatementReport(missing)).toThrow(/expected 7 bucket figures/);
    });

    it("throws on a prior window beside buckets, and on an empty bucket list", () => {
        expect(() => decodeIncomeStatementReport({...raw, prior: {from: "2025-01-01", to: "2025-07-08"}})).toThrow(/cannot also carry a prior/);
        expect(() => decodeIncomeStatementReport({...raw, buckets: []})).toThrow(/non-empty bucket array/);
        expect(() => decodeIncomeStatementReport({...raw, buckets: [{from: "2026-01-01", to: "2026-01-31"}]})).toThrow(/missing key/);
    });
});

describe("UNIT nativeDecode — the statement of cash flows over the cashflow goldens", () => {
    it("decodes columns, sections, cash lines and the reconciliation flag", () => {
        const report = decodeCashFlowStatement(golden("cashflow"));
        expect(report.kind).toBe("cashFlow");
        expect(report.buckets.map((b) => b.key)).toEqual(["2026-05", "2026-06", "2026-07"]);
        expect(report.sections.map((s) => s.kind)).toEqual(["operating", "investing"]);
        expect(report.cash.map((line) => line.name)).toEqual(["assets:bank", "assets:broker"]);
        expect(report.reconciles).toBe(true);
        // Every figure has one value per column.
        expect(report.netChange.values).toHaveLength(3);
        // The May currency exchange: 500 EUR in, $571 out, as the exchange line.
        expect(report.exchange.total.get("EUR")).toEqual({m: 50000n, p: 2});
        expect(report.exchange.total.get("$")).toEqual({m: -571n, p: 0});
    });

    it("decodes a filtered statement's own lines, which an unfiltered one doesn't have", () => {
        const raw = golden("cashflow") as Record<string, unknown>;
        const filtered = decodeCashFlowStatement({...raw, fromStarting: raw.exchange, fromRest: raw.netChange});
        expect(filtered.fromStarting).toEqual(filtered.exchange);
        expect(filtered.fromRest).toEqual(filtered.netChange);
        const whole = decodeCashFlowStatement(raw);
        expect("fromStarting" in whole || "fromRest" in whole).toBe(false);
    });

    it("decodes the single-column Total grain, whose balances take the first and last edge", () => {
        const total = decodeCashFlowStatement(golden("cashflow-total"));
        expect(total.buckets.map((b) => b.key)).toEqual(["2025-08-01..2026-07-08"]);
        expect(total.netChange.values[0]).toEqual(total.netChange.total);
        expect(total.beginningCash.values[0]).toEqual(total.beginningCash.total);
        expect(decodeCashFlowStatement(golden("cashflow-range")).buckets.map((b) => b.key)).toEqual(["2026-04", "2026-05", "2026-06", "2026-07"]);
    });

    it("refuses a figure with the wrong number of columns rather than shifting it under the wrong heading", () => {
        const raw = golden("cashflow") as {netChange: {values: unknown[]}};
        const short = {...raw, netChange: {...raw.netChange, values: raw.netChange.values.slice(1)}};
        expect(() => decodeCashFlowStatement(short)).toThrow(/2 values for 3 columns/);
    });

    it("refuses a section kind it does not know", () => {
        const raw = golden("cashflow") as {sections: {kind: string}[]};
        const bad = {...raw, sections: [{...raw.sections[0], kind: "other"}]};
        expect(() => decodeCashFlowStatement(bad)).toThrow(/kind/);
    });
});

describe("UNIT nativeDecode — PeriodReport over the networth golden", () => {
    it("decodes market-valued net worth at full computed precision", () => {
        const report = decodePeriodReport(golden("networth"));
        expect(report.rows[0]).toMatchObject({account: "assets", depth: 1});
        // 4 decimal places: a computed value, not a parsed one.
        // 2026-05-31: the stock portfolio plus the home at its then-current
        // $445,000 price and the car at $24,000 — the Other tab's first trend point.
        // 795,50 EUR at `P 2026-05-31 EUR $1.15`. The gifted GLD has no `P`
        // line, so market value reads it from the dollars its gift was written
        // against ($200 a share), and the TSLA short from its sale, which puts
        // everything in dollars:
        // `hledger -f fixtures/sample.journal bal assets -X $ --infer-market-prices
        // -e 2026-06-01 -c '$1,000.0000'` prints $528,111.4650.
        expect(report.rows[0].values[0].get("$")).toEqual({m: 5281114650n, p: 4});
        // `hledger -f fixtures/sample.journal bal type:AL -X $ --infer-market-prices
        // -e 2026-07-09 -c '$1,000.0000'` prints $210,311.6950.
        expect(report.totals[2].get("$")).toEqual({m: 2103116950n, p: 4});
    });

    // Market value reads a purchase price for what has no `P` line, so on
    // sample.journal nothing is left out, and each purchase price is named.
    it("decodes the net-worth meta lists", () => {
        const report = decodePeriodReport(golden("networth"));
        expect(report.meta?.unpriced).toEqual([]);
        expect(report.meta?.fromCosts.map((entry) => `${entry.commodity}→${entry.target}`)).toEqual(expect.arrayContaining(["GLD→$", "TSLA→$"]));
    });

    it("throws ApiShapeError when totals is missing", () => {
        expect(() => decodePeriodReport({buckets: [], rows: []})).toThrow(ApiShapeError);
    });

    it("carries each net-worth row's balance-sheet side", () => {
        const worth = decodePeriodReport(golden("networth"));
        expect(worth.rows.map((r) => [r.account, r.kind])).toEqual([
            ["assets", "asset"],
            ["assets:bank", "asset"],
            ["assets:broker", "asset"],
            ["assets:property", "asset"],
            ["assets:vehicles", "asset"],
            ["liabilities", "liability"],
            ["liabilities:cc", "liability"],
            ["liabilities:mortgage", "liability"],
        ]);
    });

    it("carries no Total on net worth", () => {
        const worth = decodePeriodReport(golden("networth"));
        expect(worth.grandTotal).toBeUndefined();
        expect(worth.rows.every((r) => !("total" in r))).toBe(true);
    });

    it("throws when the Total column is half there", () => {
        // A grand total with a row missing its total would print a blank cell
        // that reads as "no change"; a row total with no grand total has no
        // column to sit in.
        const row = {account: "assets", depth: 1, values: [{}]};
        expect(() => decodePeriodReport({buckets: ["2026-07"], periods: periodsOf(["2026-07"]), rows: [row], totals: [{}], grandTotal: {}})).toThrow(
            /total: missing amount/
        );
        expect(() => decodePeriodReport({buckets: ["2026-07"], periods: periodsOf(["2026-07"]), rows: [{...row, total: {}}], totals: [{}]})).toThrow(
            /no grand total/
        );
    });

    it("throws on a row side it does not know rather than stacking it nowhere", () => {
        const raw = {buckets: ["2026-07"], periods: periodsOf(["2026-07"]), rows: [{account: "assets", depth: 1, values: [{}], kind: "equity"}], totals: [{}]};
        expect(() => decodePeriodReport(raw)).toThrow(/kind: expected one of asset\/liability\/mixed, got "equity"/);
    });
});

describe("UNIT nativeDecode — BudgetGaps over the budget-gaps golden", () => {
    it("decodes both sections, the span, and exact totals", () => {
        const gaps = decodeBudgetGaps(golden("budget-gaps"));
        // The engine echoes the span so the section cannot mislabel its figures.
        expect(gaps.from).toBe("2026-05-01");
        expect(gaps.to).toBe("2026-07-08");

        // sample.journal budgets food, utilities, transport, subscriptions and
        // travel, so the gaps are every OTHER income and expense category with
        // activity — and nothing else: no asset, liability or equity account
        // appears in either list.
        expect(gaps.revenue.map((row) => row.account)).toEqual(["income:salary", "income:dividends"]);
        expect(gaps.revenue[0]).toMatchObject({account: "income:salary", depth: 2});
        // Credit-normal, exactly as the journal writes it.
        expect(gaps.revenue[0].total.get("$")).toEqual({m: -1132000n, p: 2});
        expect(gaps.expense.every((row) => row.account.startsWith("expenses:"))).toBe(true);
        // Largest first.
        expect(gaps.expense.map((row) => row.account)).toEqual(["expenses:housing", "expenses:depreciation", "expenses:taxes", "expenses:unknown"]);
        expect(gaps.expense[0].total.get("$")).toEqual({m: 562500n, p: 2});
    });

    it("throws when a row's total is absent, rather than rendering it as zero", () => {
        const raw = golden("budget-gaps") as {revenue: object[]; expense: object[]; from: string; to: string};
        const broken = {...raw, expense: [without(raw.expense[0] as {total: unknown}, "total")]};
        expect(() => decodeBudgetGaps(broken)).toThrow(ApiShapeError);
    });

    it("throws when a section or the span is missing", () => {
        expect(() => decodeBudgetGaps({expense: [], from: "2026-01-01", to: "2026-01-31"})).toThrow(ApiShapeError);
        expect(() => decodeBudgetGaps({revenue: [], expense: [], to: "2026-01-31"})).toThrow(ApiShapeError);
        expect(() => decodeBudgetGaps(null)).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — BudgetReport over the budget golden", () => {
    it("decodes buckets, cells, and the actual/goal pair", () => {
        const report = decodeBudgetReport(golden("budget"));
        expect(report.kind).toBe("budget");
        expect(report.buckets).toEqual(["2026-05", "2026-06", "2026-07"]);

        // What no `~` rule budgets lands in the <unbudgeted> catch-all, whose
        // goal is always null.
        const unbudgeted = report.rows[0];
        expect(unbudgeted).toMatchObject({account: "<unbudgeted>", depth: 1});
        expect(unbudgeted.cells[0].actual.get("$")).toEqual({m: -435607n, p: 2});
        expect(unbudgeted.cells[0].actual.get("EUR")).toEqual({m: 50000n, p: 2});
        expect(unbudgeted.cells[0].goal).toBeNull();
        expect(unbudgeted.cells[2].actual.get("$")).toEqual({m: -235953n, p: 2});
        expect(report.totals[1].actual.get("TSLA")).toEqual({m: -2n, p: 0});
        // The household budget's $455.00 a month.
        expect(report.totals[1].goal?.get("$")).toEqual({m: 45500n, p: 2});
        const food = report.rows.find((row) => row.account === "expenses:food");
        expect(food?.cells[0].actual.get("$")).toEqual({m: 32938n, p: 2});
        expect(food?.cells[0].goal?.get("$")).toEqual({m: 28500n, p: 2});
        // Travel's goal is yearly and lands in January: in May it is budgeted
        // but zero, an empty goal rather than a null one.
        const travel = report.rows.find((row) => row.account === "expenses:travel");
        expect(travel?.cells[0].goal?.size).toBe(0);
    });

    // Literal: the decoder's own guard, pinned on a minimal body.
    it("keeps null goal (unbudgeted) distinct from an empty-object goal (budgeted-but-zero)", () => {
        const report = decodeBudgetReport({
            buckets: ["2026-01", "2026-02"],
            periods: periodsOf(["2026-01", "2026-02"]),
            rows: [
                {account: "<unbudgeted>", depth: 1, cells: [{actual: {$: dec(-375, 0)}, goal: null}]},
                // budgeted-but-zero-this-bucket: goal is {} (empty object), NOT null.
                {
                    account: "expenses:gifts",
                    depth: 2,
                    cells: [
                        {actual: {}, goal: {}},
                        {actual: {$: dec(50, 0)}, goal: {$: dec(25, 0)}},
                    ],
                },
            ],
            totals: [{actual: {$: dec(-23, 0)}, goal: {$: dec(400, 0)}}],
            summary: {from: "2026-01-01", to: "2026-02-28", asOf: "2026-02-28", elapsedDays: 1, spanDays: 1, sections: []},
        });
        expect(report.rows[0].cells[0].goal).toBeNull();
        const gifts = report.rows[1];
        expect(gifts.cells[0].goal).not.toBeNull();
        expect(gifts.cells[0].goal?.size).toBe(0);
        expect(gifts.cells[1].goal?.get("$")).toEqual({m: 25n, p: 0});
        expect(report.totals[0].goal?.get("$")).toEqual({m: 400n, p: 0});
    });

    it("throws ApiShapeError when totals is missing", () => {
        expect(() => decodeBudgetReport({buckets: [], rows: []})).toThrow(ApiShapeError);
    });

    // The engine's span summary: magnitudes, a verdict, and the
    // sentence to say it with — the shapes the bars render without any math.
    describe("the span summary", () => {
        const bar = (overrides: Record<string, unknown> = {}) => ({
            account: "income:salary",
            income: true,
            actual: {$: dec(2000, 0)},
            goal: {$: dec(6000, 0)},
            pace: {$: dec(3000, 0)},
            remaining: {$: dec(4000, 0)},
            health: "behind",
            label: {kind: "behindPace", amount: {$: dec(1000, 0)}},
            ...overrides,
        });
        const body = (bars: unknown[]) => ({
            buckets: [],
            periods: [],
            rows: [],
            totals: [],
            summary: {
                from: "2026-01-01",
                to: "2026-06-30",
                asOf: "2026-03-31",
                elapsedDays: 90,
                spanDays: 181,
                sections: [{kind: "revenue", overall: bar({account: ""}), bars}],
            },
        });

        it("decodes sections, bars, health and labels", () => {
            const summary = decodeBudgetReport(body([bar(), bar({account: "income:mixed", health: null, label: {kind: "onPlan", amount: null}})])).summary;
            expect(summary.elapsedDays).toBe(90);
            expect(summary.spanDays).toBe(181);
            const [section] = summary.sections;
            expect(section.kind).toBe("revenue");
            expect(section.bars[0].health).toBe("behind");
            expect(section.bars[0].label.kind).toBe("behindPace");
            expect(section.bars[0].label.amount?.get("$")).toEqual({m: 1000n, p: 0});
            expect(section.bars[1].health).toBeNull();
            expect(section.bars[1].label.amount).toBeNull();
        });

        it("refuses a label or health it does not know rather than rendering a guess", () => {
            expect(() => decodeBudgetReport(body([bar({label: {kind: "wayOver", amount: null}})]))).toThrow(ApiShapeError);
            expect(() => decodeBudgetReport(body([bar({health: "fine"})]))).toThrow(ApiShapeError);
        });

        it("throws when the summary is missing", () => {
            expect(() => decodeBudgetReport({buckets: [], periods: [], rows: [], totals: []})).toThrow(ApiShapeError);
        });
    });

    it("throws ApiShapeError when a row lacks cells", () => {
        expect(() => decodeBudgetReport({buckets: ["2026-01"], rows: [{account: "a", depth: 1}], totals: []})).toThrow(ApiShapeError);
    });
});

/**
 * The view block every holdings report carries, for literals: one currency,
 * nothing to convert to, nothing left unconverted. (`sample.journal`'s
 * holdings are all in `$` too, but its euro cash puts `EUR` in `showIn`: see
 * the goldens.)
 */
const ONE_CURRENCY_VIEW = {
    totalsByCurrency: [],
    commodities: {present: ["$"], showIn: [], hasCosts: false},
    meta: {unpriced: [], fromCosts: []},
};

describe("UNIT nativeDecode — HoldingsReport over the holdings golden", () => {
    const raw = golden("holdings");

    it("decodes priced and tainted holdings, keeping nulls", () => {
        const report = decodeHoldingsReport(raw);
        expect(report.asOf).toBe("2026-07-08");
        expect(report.base).toBe("$");
        expect(report.holdings.map((h) => h.symbol)).toEqual(["VTI", "AAPL", "TSLA", "GLD"]);

        const aapl = report.holdings[1];
        expect(aapl.name).toBe("Apple Inc.");
        expect(aapl.accounts).toEqual(["assets:broker:taxable:aapl"]);
        expect(aapl.shares).toEqual({m: 195n, p: 1});
        expect(aapl.basis).toEqual({m: 4346100n, p: 3});
        expect(aapl.firstBasisDate).toBe("2024-09-16");
        expect(aapl.price).toEqual({qty: {m: 27025n, p: 2}, date: "2026-06-30", source: "directive"});
        expect(aapl.marketValue).toEqual({m: 5269875n, p: 3});
        expect(aapl.gain).toEqual({m: 923775n, p: 3});
        expect(aapl.gainPct).toBeCloseTo(21.2552633, 6);

        // A short position priced from a cost annotation rather than a P directive.
        const tsla = report.holdings[2];
        expect(tsla.shares).toEqual({m: -2n, p: 0});
        expect(tsla.price?.source).toBe("cost");
        expect(tsla.basis).toBeNull();
        expect(tsla.firstBasisDate).toBeNull();

        // Held but unpriced: every derived field stays null rather than becoming 0.
        const gld = report.holdings[3];
        expect(gld.price).toBeNull();
        expect(gld.marketValue).toBeNull();
        expect(gld.gain).toBeNull();
        expect(gld.gainPct).toBeNull();
    });

    it("decodes portfolio totals and the gainer/loser lists", () => {
        const report = decodeHoldingsReport(raw);
        expect(report.totals.marketValue).toEqual({m: 9922625n, p: 3});
        expect(report.totals.basis).toEqual({m: 9039460n, p: 3});
        expect(report.totals.gain).toEqual({m: 1513165n, p: 3});
        expect(report.totals.gainPct).toBeCloseTo(16.7395508, 6);
        expect(report.topGainers.map((h) => h.symbol)).toEqual(["AAPL", "VTI"]);
        expect(report.topLosers).toEqual([]);
    });

    it("decodes realized gains: per row, the sold-out positions, and the total that counts both", () => {
        // hledger's `bal --gain` per account is unrealized + realized: VTI's
        // $589.39 + $203.76 = $793.15, NVDA's (sold out) $184.20.
        const report = decodeHoldingsReport(raw);
        expect(report.holdings[0].symbol).toBe("VTI");
        expect(report.holdings[0].realised).toEqual({m: 20376n, p: 2});
        expect(report.closed).toEqual([{symbol: "NVDA", name: "NVDA", currency: "$", realised: {m: 18420n, p: 2}}]);
        expect(report.totals.realised).toEqual({m: 38796n, p: 2});
    });

    it("reads a report from an engine before realized gains as unknown, with no closed positions", () => {
        const report = decodeHoldingsReport({
            asOf: "2026-07-08",
            base: "$",
            holdings: [
                {
                    symbol: "X",
                    name: "X",
                    accounts: [],
                    shares: dec(1, 0),
                    basis: null,
                    price: null,
                    marketValue: null,
                    gain: null,
                    gainPct: null,
                    currency: "$",
                },
            ],
            accounts: [],
            totals: {marketValue: dec(0, 0), basis: null, gain: null, gainPct: null},
            liveAt: null,
            ...ONE_CURRENCY_VIEW,
        });
        expect(report.holdings[0].realised).toBeNull();
        expect(report.totals.realised).toBeNull();
        expect(report.closed).toEqual([]);
    });

    it("decodes each row's currency and the view block the golden carries", () => {
        const report = decodeHoldingsReport(raw);
        expect(report.holdings.map((h) => h.currency)).toEqual(["$", "$", "$", "$"]);
        // sample.journal's holdings are all in `$`: nothing split. Its euro
        // cash is money the tab can be shown in, so the control is offered.
        expect(report.holdings.every((h) => h.priceGain === null && h.currencyGain === null)).toBe(true);
        expect(report.totals.priceGain).toBeNull();
        expect(report.commodities).toEqual({present: ["$"], showIn: ["EUR"], hasCosts: false});
        expect(report.meta).toEqual({unpriced: [], fromCosts: []});
        expect(report.totalsByCurrency?.map((group) => group.currency)).toEqual(["$"]);
        expect(report.totalsByCurrency?.[0].totals.marketValue).toEqual(report.totals.marketValue);
    });

    // Literal: the shape `fixtures/conversions/multi-currency.journal` gives
    // over HTTP, shown in ₹ (the server tests hold its hledger figures).
    it("decodes a converted row's split gain, totals per currency and what stayed unconverted", () => {
        const report = decodeHoldingsReport({
            ...(raw as object),
            holdings: [
                {
                    symbol: "SAP",
                    name: "SAP",
                    accounts: [],
                    shares: dec(2, 0),
                    basis: dec(307598, 1),
                    price: null,
                    marketValue: dec(33660, 0),
                    gain: dec(29002, 1),
                    gainPct: 9.43,
                    currency: "₹",
                    priceGain: dec(1870, 0),
                    currencyGain: dec(10302, 1),
                },
            ],
            totals: {
                marketValue: dec(33660, 0),
                basis: dec(307598, 1),
                gain: dec(29002, 1),
                gainPct: 9.43,
                priceGain: dec(1870, 0),
                currencyGain: dec(10302, 1),
            },
            totalsByCurrency: [
                {currency: "₹", totals: {marketValue: dec(33660, 0), basis: null, gain: null, gainPct: null}},
                {currency: "AUD", totals: {marketValue: dec(900, 0), basis: null, gain: null, gainPct: null}},
            ],
            commodities: {present: ["₹", "AUD"], showIn: ["₹"], hasCosts: false},
            meta: {unpriced: ["AUD"], fromCosts: [{commodity: "SAP", target: "€", date: "2026-03-02", price: dec(170, 0)}]},
        });
        const sap = report.holdings[0];
        expect(sap.currency).toBe("₹");
        expect(sap.priceGain).toEqual({m: 1870n, p: 0});
        expect(sap.currencyGain).toEqual({m: 10302n, p: 1});
        expect(report.totals.currencyGain).toEqual({m: 10302n, p: 1});
        expect(report.totalsByCurrency?.map((group) => [group.currency, group.totals.marketValue])).toEqual([
            ["₹", {m: 33660n, p: 0}],
            ["AUD", {m: 900n, p: 0}],
        ]);
        expect(report.meta?.unpriced).toEqual(["AUD"]);
        expect(report.meta?.fromCosts).toEqual([{commodity: "SAP", target: "€", date: "2026-03-02", price: {m: 170n, p: 0}}]);
    });

    it("refuses a row without its currency, a meta without fromCosts, and a report without its view block", () => {
        const rows = (raw as {holdings: Record<string, unknown>[]}).holdings;
        expect(() => decodeHoldingsReport({...(raw as object), holdings: [without(rows[0], "currency")]})).toThrow(/currency/);
        expect(() => decodeHoldingsReport({...(raw as object), meta: {unpriced: []}})).toThrow(/fromCosts/);
        for (const key of ["totalsByCurrency", "commodities", "meta"]) {
            expect(() => decodeHoldingsReport(without(raw as object as Record<string, unknown>, key)), `dropping ${key} was absorbed`).toThrow(ApiShapeError);
        }
    });

    it("decodes the warning union", () => {
        const report = decodeHoldingsReport(raw);
        expect(report.warnings.map((w) => [w.symbol, w.kind])).toEqual([
            ["GLD", "unpriced"],
            ["GLD", "missing-basis"],
            ["TSLA", "negative-shares"],
        ]);
        expect(report.warnings[0].message).toMatch(/no market price/);
    });

    // Literal: sample.journal's portfolio is priced well enough to produce real
    // totals, so the "refused totals" branch has no golden.
    it("keeps null portfolio totals (honest-totals rule) with a present market value", () => {
        const report = decodeHoldingsReport({
            asOf: "2026-07-08",
            base: "$",
            holdings: [],
            accounts: [],
            totals: {marketValue: dec(10552625, 3), basis: null, gain: null, gainPct: null},
            liveAt: null,
            ...ONE_CURRENCY_VIEW,
        });
        expect(report.totals.marketValue).toEqual({m: 10552625n, p: 3});
        expect(report.totals.basis).toBeNull();
        expect(report.totals.gain).toBeNull();
        expect(report.totals.gainPct).toBeNull();
    });

    it("rejects an unknown warning kind", () => {
        expect(() => decodeHoldingsReport({...(raw as object), warnings: [{symbol: "X", kind: "surprise", message: "?"}]})).toThrow(/unknown warning kind/);
    });

    it("rejects an unknown price source", () => {
        const holdings = [{symbol: "X", name: "X", shares: dec(1, 0), price: {qty: dec(1, 0), date: "2026-01-01", source: "guess"}}];
        expect(() => decodeHoldingsReport({...(raw as object), holdings})).toThrow(/unknown price source/);
    });

    it("throws ApiShapeError when base or the candidate account list is missing", () => {
        expect(() => decodeHoldingsReport({asOf: "2026-07-08", holdings: [], accounts: [], totals: {marketValue: dec(0, 0)}})).toThrow(ApiShapeError);
        // The scope chooser's option list, demanded for the reason `accounts` is
        // demanded on the Other report: an absent key would empty the picker.
        expect(() => decodeHoldingsReport(without(raw as object as Record<string, unknown>, "accounts"))).toThrow(ApiShapeError);
    });
});

// The golden covers the happy path (below); these literals cover what
// `fixtures/sample.journal` cannot produce — an all-null row, an unknown warning
// kind, an absent key, a mantissa past the safe-integer range. Same division of
// labour every other decoder here uses, and each case says which.
describe("UNIT nativeDecode — OtherHoldingsReport", () => {
    const HOUSE = {
        account: "assets:property:house",
        name: "Family home",
        commodities: {HOUSE: dec(1, 0)},
        value: dec(17500000, 2),
        cost: dec(15000000, 2),
        change: dec(2500000, 2),
        changePct: 16.67,
        currency: "$",
    };
    const RAW = {
        asOf: "2026-07-08",
        base: "$",
        holdings: [HOUSE],
        accounts: ["assets:partners:acme", "assets:property:house", "assets:vehicles:van"],
        totals: {value: dec(17500000, 2), cost: dec(15000000, 2), change: dec(2500000, 2), changePct: 16.67},
        warnings: [{account: "assets:foreign", kind: "unpriced", message: "no market price for FOO"}],
        liveAt: null,
        ...ONE_CURRENCY_VIEW,
    };

    it("decodes the committed golden: a commodity-booked home and a dollar-booked car", () => {
        const report = decodeOtherHoldingsReport(golden("holdings-other"));

        expect(report.asOf).toBe("2026-07-08");
        expect(report.base).toBe("$");
        expect(report.holdings.map((h) => h.account)).toEqual(["assets:property:home", "assets:vehicles:car"]);

        // `1 HOME @ $420,000.00`, revalued by `P 2026-06-30 HOME $468,000.00`.
        const home = report.holdings[0];
        expect(home.name).toBe("Family home"); // the `name:` tag, not the last segment
        expect(home.commodities.get("HOME")).toEqual({m: 1n, p: 0});
        expect(home.value).toEqual({m: 46800000n, p: 2});
        expect(home.change).toEqual({m: 4800000n, p: 2});
        expect(home.changePct).toBeCloseTo(11.4285714, 6);

        // Dollar-booked, and depreciated through a SIBLING account tagged
        // `valuation: depreciation`. The two roll into one row, so cost stays
        // gross at $28,000.00 while value is net at $20,500.00 — which is the
        // only way this row can report the loss at all. Posted straight at the
        // asset, the two moved together and the change read $0.00.
        const car = report.holdings[1];
        expect(car.commodities.get("$")).toEqual({m: 2050000n, p: 2});
        expect(car.value).toEqual({m: 2050000n, p: 2});
        expect(car.cost).toEqual({m: 2800000n, p: 2});
        expect(car.change).toEqual({m: -750000n, p: 2});
        expect(car.changePct).toBeCloseTo(-26.7857142, 6);

        expect(report.totals.value).toEqual({m: 48850000n, p: 2});
        expect(report.totals.cost).toEqual({m: 44800000n, p: 2});
        expect(report.totals.changePct).toBeCloseTo(9.0401785, 6);
        // Everything in scope is priced, so nothing is refused.
        expect(report.warnings).toEqual([]);
    });

    it("keeps cost at the precision the engine sent, rather than normalizing it to cents", () => {
        // `cost` for the home arrives as {mantissa: "420000", places: 0} — a
        // whole-dollar cost from a `@ $420,000.00` annotation. Exact is exact;
        // display rounding happens at format time and nowhere else.
        const report = decodeOtherHoldingsReport(golden("holdings-other"));
        expect(report.holdings[0].cost).toEqual({m: 420000n, p: 0});
    });

    it("decodes the Other trend with the STOCK series decoder, which is the contract", () => {
        // Byte-identical wire shape, so there is deliberately no second decoder.
        const series = decodeHoldingsSeries(golden("holdings-other-series"));

        expect(series.base).toBe("$");
        expect(series.hasBasis).toBe(true);
        expect(series.points.map((p) => p.bucket)).toEqual(["2026-05", "2026-06", "2026-07"]);
        // The June revaluation ($445,000 → $468,000) is visible as a step.
        expect(series.points[0].marketValue).toEqual({m: 46900000n, p: 2});
        expect(series.points[1].marketValue).toEqual({m: 48850000n, p: 2});
    });

    it("decodes an account-keyed row, its as-written commodities, and the warning", () => {
        const report = decodeOtherHoldingsReport(RAW);
        expect(report.asOf).toBe("2026-07-08");
        expect(report.base).toBe("$");
        expect(report.holdings.map((h) => h.account)).toEqual(["assets:property:house"]);
        const house = report.holdings[0];
        expect(house.name).toBe("Family home");
        // MixedAmount, exact: "1 HOUSE" is what makes the row revalue at all.
        expect(house.commodities.get("HOUSE")).toEqual({m: 1n, p: 0});
        expect(house.value).toEqual({m: 17500000n, p: 2});
        expect(house.cost).toEqual({m: 15000000n, p: 2});
        expect(house.change).toEqual({m: 2500000n, p: 2});
        expect(house.changePct).toBeCloseTo(16.67, 6);
        expect(report.totals.value).toEqual({m: 17500000n, p: 2});
        expect(report.warnings).toEqual([{account: "assets:foreign", kind: "unpriced", message: "no market price for FOO"}]);
    });

    it("keeps every nullable field null rather than folding it to zero (DRY-3)", () => {
        const report = decodeOtherHoldingsReport({
            ...RAW,
            holdings: [{...HOUSE, value: null, cost: null, change: null, changePct: null}],
            totals: {value: dec(0, 0), cost: null, change: null, changePct: null},
        });
        expect(report.holdings[0].value).toBeNull();
        expect(report.holdings[0].cost).toBeNull();
        expect(report.holdings[0].change).toBeNull();
        expect(report.holdings[0].changePct).toBeNull();
        expect(report.totals.cost).toBeNull();
        expect(report.totals.change).toBeNull();
        expect(report.totals.changePct).toBeNull();
        // `value` is the one unconditional total: an all-unpriced report sums to
        // zero, which is a different fact from "no total".
        expect(report.totals.value).toEqual({m: 0n, p: 0});
    });

    it("decodes the scope chooser's candidate account list, which is wider than the rows", () => {
        const report = decodeOtherHoldingsReport(RAW);

        // Scope- and date-independent by contract, so it names accounts that are
        // NOT rows of this particular report — that is the point of it.
        expect(report.accounts).toEqual(["assets:partners:acme", "assets:property:house", "assets:vehicles:van"]);
        expect(report.holdings.map((h) => h.account)).toEqual(["assets:property:house"]);
    });

    it("throws rather than defaulting an absent candidate list to an empty picker", () => {
        expect(() => decodeOtherHoldingsReport(without(RAW, "accounts"))).toThrow(ApiShapeError);
        // And a non-string member is a broken contract, not something to coerce.
        expect(() => decodeOtherHoldingsReport({...RAW, accounts: ["ok", 7]})).toThrow(ApiShapeError);
    });

    it("freezes what it emits, like its neighbours", () => {
        const report = decodeOtherHoldingsReport(RAW);
        expect(Object.isFrozen(report)).toBe(true);
        expect(Object.isFrozen(report.holdings[0])).toBe(true);
        expect(Object.isFrozen(report.accounts)).toBe(true);
        expect(Object.isFrozen(report.totals)).toBe(true);
        expect(Object.isFrozen(report.warnings[0])).toBe(true);
    });

    it("throws rather than defaulting an absent balance to an empty amount", () => {
        // An account with no balance is not a row at all (membership demands a
        // non-zero one), so an absent `commodities` means a broken contract —
        // and the Holding cell would silently read as a currency-only asset.
        expect(() => decodeOtherHoldingsReport({...RAW, holdings: [{account: "a", name: "a", value: dec(1, 0)}]})).toThrow(ApiShapeError);
    });

    it("rejects an unknown warning kind", () => {
        expect(() => decodeOtherHoldingsReport({...RAW, warnings: [{account: "a", kind: "surprise", message: "?"}]})).toThrow(/unknown warning kind/);
    });

    it("accepts the engine's unpriced-cost warning kind", () => {
        // The wire's second kind (a stranded at-cost basis under a priced
        // value); rejecting it would ApiShapeError the whole report.
        const warning = {account: "a", kind: "unpriced-cost", message: "cost unknown"};
        expect(decodeOtherHoldingsReport({...RAW, warnings: [warning]}).warnings[0]).toEqual(warning);
    });

    it("throws ApiShapeError when any unconditional key is missing", () => {
        const ok = {asOf: "2026-07-08", base: "$", holdings: [], accounts: [], totals: {value: dec(0, 0)}, warnings: [], liveAt: null, ...ONE_CURRENCY_VIEW};
        expect(decodeOtherHoldingsReport(ok).holdings).toEqual([]);
        for (const key of ["asOf", "base", "holdings", "accounts", "totals", "warnings", "liveAt", "totalsByCurrency", "commodities", "meta"] as const) {
            expect(() => decodeOtherHoldingsReport(without(ok, key)), `dropping ${key} was absorbed`).toThrow(ApiShapeError);
        }
    });

    it("guards the mantissa past Number.MAX_SAFE_INTEGER, like every other Dec on this wire", () => {
        const huge = {mantissa: "90071992547409910000", places: 2};
        const report = decodeOtherHoldingsReport({...RAW, holdings: [{...HOUSE, value: huge}]});
        expect(report.holdings[0].value).toEqual({m: 90071992547409910000n, p: 2});
    });
});

describe("UNIT nativeDecode — HoldingsSeries over the holdings-series golden", () => {
    it("decodes points with labels and basis", () => {
        const series = decodeHoldingsSeries(golden("holdings-series"));
        expect(series.base).toBe("$");
        expect(series.hasBasis).toBe(true);
        expect(series.points).toHaveLength(3);
        expect(series.points[0]).toMatchObject({date: "2026-05-31", bucket: "2026-05", label: "May 2026"});
        expect(series.points[0].marketValue).toEqual({m: 10045300n, p: 3});
        expect(series.points[0].basis).toEqual({m: 9039460n, p: 3});
        expect(series.points[2].date).toBe("2026-07-08");
    });

    it("reads an absent notShown as nothing left out, and keeps one the engine sends", () => {
        expect(decodeHoldingsSeries(golden("holdings-series")).notShown).toEqual([]);
        expect(decodeHoldingsSeries({...(golden("holdings-series") as object), notShown: ["€"]}).notShown).toEqual(["€"]);
    });

    // Literal: every point in the golden has a basis.
    it("keeps a null basis null", () => {
        const series = decodeHoldingsSeries({
            base: "$",
            points: [{date: "2026-05-31", bucket: "2026-05", label: "May 2026", marketValue: dec(10045300, 3), basis: null, flow: dec(0, 0), returnPct: null}],
            hasBasis: false,
            anchor: null,
            returnAnchor: null,
            liveAt: null,
        });
        expect(series.points[0].basis).toBeNull();
        expect(series.hasBasis).toBe(false);
    });

    it("throws ApiShapeError when points is missing", () => {
        expect(() => decodeHoldingsSeries({base: "$"})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — InsightsReport over the insights golden", () => {
    const raw = golden("insights");

    it("decodes the comparison period and the metric deltas", () => {
        const report = decodeInsightsReport(raw);
        expect(report.base).toBe("$");
        expect(report.journalStart).toBe("2024-07-01");
        expect(report.period).toEqual({
            start: "2025-07-01",
            mid: "2026-01-03",
            end: "2026-07-08",
            prevStart: "2025-07-01",
            prevEnd: "2026-01-03",
            currStart: "2026-01-04",
            currEnd: "2026-07-08",
        });

        expect(report.revenue.current.get("$")).toEqual({m: 3401000n, p: 2});
        expect(report.revenue.previous.get("$")).toEqual({m: 3399750n, p: 2});
        expect(report.revenue.delta.get("$")).toEqual({m: 1250n, p: 2});
        expect(report.revenue.pct).toBeCloseTo(0.0367674, 6);
        // a multi-commodity metric keeps every commodity
        expect(report.expenses.delta.get("EUR")).toEqual({m: -47575n, p: 2});
        expect(report.netWorth.current.get("$")).toEqual({m: 2103116950n, p: 4});
        expect(report.cashBalance.delta.get("$")).toEqual({m: 1523496n, p: 2});
    });

    it("decodes what the lists leave out, the meta and the Commodities offer", () => {
        const report = decodeInsightsReport(raw);
        // As recorded, the lists count dollars; the euro hotel bills are named.
        expect(report.notShown).toEqual(["EUR"]);
        expect(report.meta?.unpriced).toEqual([]);
        expect(report.meta?.fromCosts.map((entry) => entry.commodity)).toEqual(["GLD", "TSLA"]);
        expect(report.commodities?.present[0]).toBe("$");
        // An engine from before the field sends none: nothing is named.
        expect(decodeInsightsReport({...(raw as object), notShown: undefined}).notShown).toEqual([]);
    });

    it("decodes cost of living and investment performance", () => {
        const report = decodeInsightsReport(raw);
        // +$3,500 on the current side alone: the 2026-06-30 vehicle depreciation
        // is an expense, and the 2025-06-30 one falls before the previous window.
        expect(report.costOfLiving.currentTotal.get("$")).toEqual({m: 1790895n, p: 2});
        expect(report.costOfLiving.previousTotal.get("$")).toEqual({m: 1600007n, p: 2});
        expect(report.costOfLiving.monthsCurrent).toBe(6);
        expect(report.costOfLiving.monthsPrevious).toBe(6);

        expect(report.investment.current.gain).toEqual({m: 562675n, p: 3});
        expect(report.investment.current.gainPct).toBeCloseTo(5.119905, 6);
        expect(report.investment.previous.gain).toEqual({m: 124425n, p: 2});
    });

    it("decodes change rows, movers, and top transactions", () => {
        const report = decodeInsightsReport(raw);
        const rent = report.expenseChanges[0];
        expect(rent.account).toBe("expenses:housing:rent");
        expect(rent.current).toEqual({m: 1125000n, p: 2});
        expect(rent.previous).toEqual({m: 1305000n, p: 2});
        expect(rent.delta).toEqual({m: -180000n, p: 2});
        expect(rent.pct).toBeCloseTo(-13.7931034, 6);
        expect(rent.kind).toBe("changed");
        expect(report.revenueChanges.map((r) => r.account)).toEqual(["income:dividends", "income:salary"]);

        expect(report.movers.map((m) => m.symbol)).toEqual(["AAPL", "VTI", "GLD"]);
        expect(report.movers[0].name).toBe("Apple Inc.");
        expect(report.movers[0].gain).toEqual({m: 327525n, p: 3});
        expect(report.movers[0].startEstimated).toBe(false);
        // GLD's window start fell back to purchase cost — the UI caveats this row.
        expect(report.movers[2].startEstimated).toBe(true);

        // The index moved 141 → 144 when sample.journal gained three earlier
        // entries (two 2024-07-01 opening positions and the 2025-06-30
        // depreciation), then to 219 with the 75 subscription charges before
        // it; the transaction itself is the same one.
        const top = report.topTxns[0];
        expect(top).toMatchObject({index: 219, date: "2026-01-27", description: "Acme Corp | January salary"});
        expect(top.amount).toEqual({m: 566000n, p: 2});
    });

    it("decodes top payees, with a null previous for a payee new this period", () => {
        const report = decodeInsightsReport(raw);
        // Card payments (Chase) and the paycheck (Acme Corp) are never payees.
        expect(report.topPayees.map((row) => row.payee)).not.toContain("Chase");
        expect(report.topPayees.map((row) => row.payee)).not.toContain("Acme Corp");
        const rent = report.topPayees[0];
        expect(rent).toMatchObject({payee: "Oakview Properties", current: {m: 1125000n, p: 2}, previous: {m: 1305000n, p: 2}, delta: {m: -180000n, p: 2}});
        expect(rent.pct).toBeCloseTo(-13.7931034, 6);
        const airline = report.topPayees.find((row) => row.payee === "Delta Airlines");
        expect(airline).toMatchObject({current: {m: 41280n, p: 2}, previous: null, delta: null, pct: null});
    });

    it("refuses a top payee with no payee name", () => {
        const base = raw as {topPayees: Record<string, unknown>[]};
        const nameless = {...base.topPayees[0], payee: undefined};
        expect(() => decodeInsightsReport({...(raw as object), topPayees: [nameless]})).toThrow(ApiShapeError);
    });

    // Additive: a line standing for a month of recognition entries.
    it("decodes a top transaction's recognition month, null when absent, and refuses a bad one", () => {
        const base = raw as {topTxns: Record<string, unknown>[]};
        expect(decodeInsightsReport(raw).topTxns[0].recognition).toBeNull();
        const line = {...base.topTxns[0], recognition: {month: "2026-11", count: 37}};
        expect(decodeInsightsReport({...(raw as object), topTxns: [line]}).topTxns[0].recognition).toEqual({month: "2026-11", count: 37});
        expect(() => decodeInsightsReport({...(raw as object), topTxns: [{...line, recognition: {month: "Nov", count: 37}}]})).toThrow(ApiShapeError);
        expect(() => decodeInsightsReport({...(raw as object), topTxns: [{...line, recognition: {month: "2026-11", count: 0}}]})).toThrow(ApiShapeError);
    });

    // Literal: sample.journal produces only `changed` rows.
    it("decodes the `ended` change kind and rejects anything else", () => {
        const base = raw as {expenseChanges: unknown[]};
        const row = {account: "expenses:gone", current: dec(0, 2), previous: dec(5000, 2), delta: dec(-5000, 2), pct: -100, kind: "ended"};
        const report = decodeInsightsReport({...(raw as object), expenseChanges: [row]});
        expect(report.expenseChanges[0].kind).toBe("ended");
        expect(base.expenseChanges.length).toBeGreaterThan(0);

        expect(() => decodeInsightsReport({...(raw as object), expenseChanges: [{...row, kind: "new"}]})).toThrow(/unknown change kind/);
    });

    it("throws ApiShapeError when base is missing", () => {
        expect(() => decodeInsightsReport({period: {}})).toThrow(ApiShapeError);
    });

    // Investment Performance hides on `!hasHoldings`, so an absent key
    // must not quietly read as "no holdings" and hide a real box.
    it("decodes hasHoldings and refuses its absence", () => {
        expect(decodeInsightsReport(raw).hasHoldings).toBe(true);
        expect(decodeInsightsReport({...(raw as object), hasHoldings: false}).hasHoldings).toBe(false);
        expect(() => decodeInsightsReport(without(raw as {hasHoldings: boolean}, "hasHoldings"))).toThrow(/hasHoldings/);
    });
});

describe("UNIT nativeDecode — SaasReport over the saas golden", () => {
    // sample.journal declares no `kpi:`: the household shape — nothing
    // available, tier-A months, both halves present for the Runway box.
    const raw = golden("saas") as Record<string, unknown> & {months: Record<string, unknown>[]; current: Record<string, unknown>};

    it("decodes the household shape: nothing available, tier-A figures only", () => {
        const report = decodeSaasReport(raw);
        expect(report.base).toBe("$");
        expect(report.period.currEnd).toBe("2026-07-08");
        expect(report.available).toEqual({
            recurring: false,
            customers: false,
            business: false,
            cogs: false,
            dimensions: [],
            customersHiddenReason: null,
            coveragePct: null,
            inferredCustomers: false,
            billingCustomers: false,
            closedThrough: null,
        });
        expect(report.months.every((month) => !month.open)).toBe(true);
        expect(report.current.burnMultipleBasis).toBeNull();
        expect(report.current.netBurnAdjusted).toBeNull();
        // A household has no deferred revenue or receivable, so
        // runway is on cash burn and there is no adjusted burn.
        expect(report.current.runwayBasis).toBe("cash");
        expect(report.current.netBurnAdjustedAvg3).toBeNull();
        expect(report.months[0].netBurnAdjusted).toBeNull();
        expect(report.current.billingCustomers).toBeNull();
        expect(report.months[0]).toMatchObject({month: "2025-07", partial: false, customers: null, bridge: null, cogs: null, deferredEnd: null});
        expect(report.months[0].revenue).toEqual({m: 566000n, p: 2});
        // 1.000,00 EUR at `P 2025-07-31 EUR $1.10`; `hledger bal type:C -V -e 2025-08-01` prints $31,292.49.
        expect(report.months[0].cashEnd).toEqual({m: 312924900n, p: 4});
        expect(report.months.at(-1)?.partial).toBe(true);
        expect(report.current.arr).toBeNull();
        expect(report.current.bridge).toBeNull();
        expect(report.segments).toEqual([]);
        expect(report.bridgeCustomers).toBeNull();
        expect(report.topCustomers).toEqual([]);
        expect(report.customerMatrix).toBeNull();
        expect(report.unvalued.size).toBe(0);
    });

    it("refuses an absent unconditional field rather than reading it as zero", () => {
        expect(() => decodeSaasReport(without(raw, "available"))).toThrow(/available/);
        expect(() => decodeSaasReport({...raw, months: [without(raw.months[0], "netBurn")]})).toThrow(/netBurn/);
        expect(() => decodeSaasReport({...raw, current: without(raw.current, "revenue")})).toThrow(/revenue/);
        expect(() => decodeSaasReport({...raw, available: {...(raw.available as object), customersHiddenReason: "nope"}})).toThrow(/customersHiddenReason/);
    });

    // Literal: the golden is a household. These are the startup tiers'
    // optional blocks, in their wire shape.
    it("decodes the startup tiers: bridge, segments, bridge customers, top customers, matrix, unvalued", () => {
        const bridge = {
            new: dec(150000, 2),
            expansion: dec(110000, 2),
            contraction: dec(15000, 2),
            churn: dec(80000, 2),
            reactivation: dec(60000, 2),
            other: dec(0, 2),
            newLogos: 1,
            churnedLogos: 3,
            reactivatedLogos: 2,
        };
        const customer = {customer: "Fjord Studio", name: "Fjord Studio", segment: "smb", amount: dec(35000, 2), inferred: false};
        const report = decodeSaasReport({
            ...raw,
            available: {
                recurring: true,
                customers: false,
                business: true,
                cogs: true,
                dimensions: ["segment"],
                customersHiddenReason: "low-coverage",
                coveragePct: 62.5,
                inferredCustomers: true,
                billingCustomers: false,
            },
            months: [{...raw.months[0], customers: 8, bridge, cogs: dec(117000, 2), deferredEnd: dec(1040000, 2)}],
            current: {
                ...raw.current,
                mrr: dec(585000, 2),
                arr: dec(70200, 0),
                nrrPct: 120.8,
                burnMultiple: 1.62,
                bridge,
                customers: 8,
                cashOutDate: "2032-01-01",
            },
            segments: [
                {
                    key: "segment",
                    rows: [
                        {value: "mid", mrrCurr: dec(290000, 2), mrrPrev: dec(110000, 2), customersCurr: 3, nrrPct: 127.3},
                        {value: "(unassigned)", mrrCurr: dec(0, 0), mrrPrev: dec(0, 0)},
                    ],
                },
            ],
            bridgeCustomers: {new: [], expansion: [], contraction: [], churn: [customer], reactivation: [{...customer, segment: undefined, inferred: true}]},
            topCustomers: [{customer: "Granite Health", name: "Granite Health", mrr: dec(150000, 2), pct: 25.6}],
            customerMatrix: [{customer: "acme-1", name: "Acme", values: [dec(50000, 2)]}],
            unvalued: {EUR: dec(12000, 2)},
        });
        expect(report.available.customersHiddenReason).toBe("low-coverage");
        expect(report.available.coveragePct).toBe(62.5);
        expect(report.months[0].bridge?.churnedLogos).toBe(3);
        expect(report.months[0].deferredEnd).toEqual({m: 1040000n, p: 2});
        expect(report.current.arr).toEqual({m: 70200n, p: 0});
        expect(report.current.cashOutDate).toBe("2032-01-01");
        expect(report.current.grrPct).toBeNull();
        expect(report.segments[0].rows[0]).toMatchObject({value: "mid", customersCurr: 3, arpa: null, nrrPct: 127.3, bridge: null});
        expect(report.segments[0].rows[1].customersCurr).toBeNull();
        expect(report.bridgeCustomers?.churn[0]).toEqual({
            customer: "Fjord Studio",
            name: "Fjord Studio",
            segment: "smb",
            amount: {m: 35000n, p: 2},
            inferred: false,
        });
        expect(report.bridgeCustomers?.reactivation[0].segment).toBeNull();
        expect(report.topCustomers[0].pct).toBe(25.6);
        expect(report.customerMatrix?.[0]).toEqual({customer: "acme-1", name: "Acme", segment: null, values: [{m: 50000n, p: 2}]});
        expect(report.unvalued.get("EUR")).toEqual({m: 12000n, p: 2});
    });

    // Adjusted burn, the runway basis and billings customers, in their wire shape.
    it("decodes adjusted burn, the runway basis and customers from billings", () => {
        const report = decodeSaasReport({
            ...raw,
            available: {
                ...(raw.available as object),
                recurring: true,
                business: true,
                customersHiddenReason: "billing-clearing",
                coveragePct: 100,
                billingCustomers: true,
            },
            months: [{...raw.months[0], netBurnAdjusted: dec(372000, 2)}],
            current: {
                ...raw.current,
                netBurnAdjustedAvg3: dec(369333, 2),
                runwayBasis: "adjusted",
                billingCustomers: {
                    customers: 2,
                    customerGrowthPct: -50,
                    newLogos: 1,
                    lapsedLogos: 1,
                    logoChurnPct: 50,
                    acv: dec(1260000, 2),
                    windowShort: true,
                    inferred: false,
                },
            },
            previous: {...(raw.previous as object), billingCustomers: {customers: 4, newLogos: 4, lapsedLogos: 0, windowShort: true, inferred: true}},
        });
        expect(report.available.billingCustomers).toBe(true);
        expect(report.months[0].netBurnAdjusted).toEqual({m: 372000n, p: 2});
        expect(report.current.netBurnAdjustedAvg3).toEqual({m: 369333n, p: 2});
        expect(report.current.runwayBasis).toBe("adjusted");
        expect(report.current.billingCustomers).toEqual({
            customers: 2,
            customerGrowthPct: -50,
            newLogos: 1,
            lapsedLogos: 1,
            logoChurnPct: 50,
            acv: {m: 1260000n, p: 2},
            windowShort: true,
            inferred: false,
        });
        expect(report.previous.billingCustomers).toMatchObject({customerGrowthPct: null, logoChurnPct: null, acv: null, inferred: true});
        expect(() => decodeSaasReport({...raw, current: {...raw.current, runwayBasis: "vibes"}})).toThrow(/runwayBasis/);
        expect(() =>
            decodeSaasReport({...raw, current: {...raw.current, billingCustomers: {customers: 1, newLogos: 0, lapsedLogos: 0, inferred: false}}})
        ).toThrow(/windowShort/);
        expect(() => decodeSaasReport({...raw, available: without(raw.available as {billingCustomers: boolean}, "billingCustomers")})).toThrow(
            /billingCustomers/
        );
    });

    // The data horizon, open months and burn-multiple basis, in their wire shape.
    it("decodes the data horizon, open months and the burn multiple's basis", () => {
        const report = decodeSaasReport({
            ...raw,
            available: {...(raw.available as object), recurring: true, closedThrough: "2026-06"},
            months: [raw.months[0], {...raw.months[1], partial: true, open: true}],
            current: {...raw.current, burnMultiple: 1.6322, burnMultipleBasis: "adjusted", netBurnAdjusted: dec(4407000, 2)},
        });
        expect(report.available.closedThrough).toBe("2026-06");
        expect(report.months.map((month) => month.open)).toEqual([false, true]);
        expect(report.current.burnMultipleBasis).toBe("adjusted");
        expect(report.current.netBurnAdjusted).toEqual({m: 4407000n, p: 2});
        expect(() => decodeSaasReport({...raw, available: {...(raw.available as object), closedThrough: "June"}})).toThrow(/closedThrough/);
        expect(() => decodeSaasReport({...raw, months: [{...raw.months[0], open: "yes"}]})).toThrow(/open/);
        expect(() => decodeSaasReport({...raw, current: {...raw.current, burnMultipleBasis: "vibes"}})).toThrow(/burnMultipleBasis/);
    });

    it("refuses a customer matrix row that doesn't line up with the months", () => {
        expect(() => decodeSaasReport({...raw, customerMatrix: [{customer: "a", name: "a", values: []}]})).toThrow(/monthly values/);
    });
});

describe("UNIT nativeDecode — SubscriptionsReport over the subscriptions golden", () => {
    const raw = golden("subscriptions");

    it("decodes the detected monthly charges", () => {
        const report = decodeSubscriptionsReport(raw);
        expect(report.asOf).toBe("2026-07-08");
        expect(report.lookbackStart).toBe("2024-07-08");

        const rent = report.monthly[0];
        expect(rent.payee).toBe("Oakview Properties");
        expect(rent.commodity).toBe("$");
        expect(rent.cadence).toBe("monthly");
        expect(rent.typicalAmount).toEqual({m: 187500n, p: 2});
        expect(rent.annualizedCost).toEqual({m: 22500n, p: 0});
        expect(rent.occurrences).toBe(24);
        expect(rent.firstSeen).toBe("2024-08-01");
        expect(rent.lastSeen).toBe("2026-07-01");
        expect(rent.nextExpected).toBe("2026-08-01");
        expect(rent.accounts).toEqual(["expenses:housing:rent"]);
        expect(rent.manual).toBe(false);
        // Each list's yearly cost, one entry per commodity, and the control's choices.
        expect(report.monthlyTotals).toEqual([{commodity: "$", perYear: {m: 2286564n, p: 2}}]);
        expect(report.annualTotals).toEqual([{commodity: "$", perYear: {m: 13900n, p: 2}}]);
        expect(report.meta).toEqual({unpriced: [], fromCosts: []});
        expect(report.commodities?.present).toEqual(["$", "EUR"]);
    });

    it("finds Prime as the only annual subscription, and that is deliberate", () => {
        const report = decodeSubscriptionsReport(raw);

        // This briefly listed `annual vehicle depreciation`. We gave
        // sample.journal two vehicle write-downs a year apart, and while they
        // shared one description they were a twice-seen, same-account expense —
        // exactly the shape the cadence detector matches. The detector was not
        // wrong; the FIXTURE was, because a non-cash depreciation entry listed
        // under Subscriptions is the demo journal teaching something false.
        //
        // The two entries are now described distinctly (`vehicle depreciation
        // FY2025` / `FY2026`), which is also just better bookkeeping. This
        // assertion is the guard: if a future fixture edit makes the demo
        // journal claim a depreciation charge is a subscription again, it fails
        // here rather than being noticed by a user browsing the demo.
        expect(report.annual.map((row) => row.payee)).toEqual(["Amazon"]);
        expect(report.annual[0]).toMatchObject({cadence: "annual", occurrences: 2, nextExpected: "2026-08-14", accounts: ["expenses:subscriptions"]});
        expect(report.annual[0].typicalAmount).toEqual({m: 13900n, p: 2});
        // And the gym, cancelled after 2025-10, has dropped off; Spotify shows
        // its new price, the median of its charges in the window.
        expect(report.monthly.map((row) => row.payee)).toEqual(["Oakview Properties", "Netflix", "Spotify", "Apple"]);
        expect(report.monthly[2].typicalAmount).toEqual({m: 1199n, p: 2});
    });

    // Literal: sample.journal carries no `subscription:true` tag, so the manual
    // flag is `false` everywhere in the golden.
    it("decodes a manually-tagged subscription", () => {
        const report = decodeSubscriptionsReport({
            asOf: "2026-07-08",
            lookbackStart: "2024-07-08",
            monthly: [],
            annual: [
                {
                    payee: "Domain Registrar",
                    commodity: "",
                    cadence: "annual",
                    typicalAmount: dec(1800, 2),
                    annualizedCost: dec(1800, 2),
                    occurrences: 2,
                    firstSeen: "2024-09-01",
                    lastSeen: "2025-09-01",
                    nextExpected: "2026-09-01",
                    accounts: ["expenses:online"],
                    manual: true,
                },
            ],
            monthlyTotals: [],
            annualTotals: [{commodity: "", perYear: dec(1800, 2)}],
        });
        expect(report.annual[0].cadence).toBe("annual");
        expect(report.annual[0].manual).toBe(true);
        // The bare-number commodity is a commodity like any other, not a missing one.
        expect(report.annual[0].commodity).toBe("");
        expect(report.annualTotals[0].commodity).toBe("");
    });

    it("rejects an unknown cadence", () => {
        const bad = {...(raw as object), monthly: [{...(raw as {monthly: object[]}).monthly[0], cadence: "weekly"}]};
        expect(() => decodeSubscriptionsReport(bad)).toThrow(/unknown cadence/);
    });

    it("throws ApiShapeError when lookbackStart is missing", () => {
        expect(() => decodeSubscriptionsReport({asOf: "2026-07-08"})).toThrow(ApiShapeError);
    });

    it("throws ApiShapeError when a charge has no commodity, rather than assuming dollars", () => {
        const row = without((raw as {monthly: object[]}).monthly[0] as {commodity: string}, "commodity");
        expect(() => decodeSubscriptionsReport({...(raw as object), monthly: [row]})).toThrow(/commodity/);
    });

    it("throws ApiShapeError when a list's totals are missing, rather than reading nothing spent", () => {
        expect(() => decodeSubscriptionsReport(without(raw as {monthlyTotals: object}, "monthlyTotals"))).toThrow(/monthlyTotals/);
    });
});

// ---------------------------------------------------------------------------
// DRY-3: a missing amount is an error, never a zero
// ---------------------------------------------------------------------------

describe("UNIT nativeDecode — a missing MixedAmount throws instead of rendering zero", () => {
    // decodeMixed used to return an empty Map for undefined, so a renamed or
    // dropped Rust field became `$0.00` (format.ts fmtBase) / `0`
    // (ReportTable.svelte) with nothing raising on either side of the wire.
    const row = (extra: object) => ({sections: [{title: "Assets", rows: [{account: "assets", depth: 1, ...extra}], total: {}}], grandTotal: {}});

    it("a report missing `inclusive` throws rather than rendering zero", () => {
        expect(() => decodeSectionedReport(row({own: {}}))).toThrow(ApiShapeError);
        expect(() => decodeSectionedReport(row({own: {}}))).toThrow(/inclusive: missing amount/);
    });

    it("a report missing `own` throws", () => {
        expect(() => decodeSectionedReport(row({inclusive: {}}))).toThrow(/own: missing amount/);
    });

    it("a section missing `total` throws", () => {
        expect(() => decodeSectionedReport({sections: [{title: "Assets", rows: []}], grandTotal: {}})).toThrow(/total: missing amount/);
    });

    it("a report missing `grandTotal` throws", () => {
        expect(() => decodeSectionedReport({sections: []})).toThrow(/grandTotal: missing amount/);
    });

    it("a period report missing a bucket value throws", () => {
        const bad = {buckets: ["2026-07"], periods: periodsOf(["2026-07"]), rows: [{account: "a", depth: 1, values: [undefined]}], totals: [{}]};
        expect(() => decodePeriodReport(bad)).toThrow(/values\[0\]: missing amount/);
    });

    it("a budget cell missing `actual` throws", () => {
        const bad = {buckets: ["2026-07"], periods: periodsOf(["2026-07"]), rows: [{account: "a", depth: 1, cells: [{goal: null}]}], totals: []};
        expect(() => decodeBudgetReport(bad)).toThrow(/actual: missing amount/);
    });

    it("an insights metric missing `delta` throws", () => {
        const bad = {...(golden("insights") as object), revenue: {current: {}, previous: {}, pct: 0}};
        expect(() => decodeInsightsReport(bad)).toThrow(/delta: missing amount/);
    });

    it("still decodes an EMPTY amount `{}` as an empty Map — absent and empty are different facts", () => {
        const report = decodeSectionedReport(row({own: {}, inclusive: {}}));
        expect(report.sections[0].rows[0].inclusive.size).toBe(0);
        expect(report.grandTotal.size).toBe(0);
    });
});

// ---------------------------------------------------------------------------
// DRY-3: the cross-language rename guard
// ---------------------------------------------------------------------------

/** Deep-clone `node`, renaming every key whose collapsed path equals `target`. */
function renameKeyAt(node: unknown, path: string, target: string): unknown {
    if (Array.isArray(node)) return node.map((child) => renameKeyAt(child, `${path}[]`, target));
    if (node !== null && typeof node === "object") {
        const out: Record<string, unknown> = {};
        for (const [key, value] of Object.entries(node)) {
            const child = `${path}.${key}`;
            out[child === target ? `${key}Renamed` : key] = renameKeyAt(value, child, target);
        }
        return out;
    }
    return node;
}

/** Every key path in `node`, with array indices collapsed to `[]`. */
function keyPaths(node: unknown, path: string, out: Set<string>): void {
    if (Array.isArray(node)) {
        for (const child of node) keyPaths(child, `${path}[]`, out);
    } else if (node !== null && typeof node === "object") {
        for (const [key, value] of Object.entries(node)) {
            out.add(`${path}.${key}`);
            keyPaths(value, `${path}.${key}`, out);
        }
    }
}

/** Structural snapshot of a decoded report — Maps and BigInts made comparable. */
function shape(value: unknown): string {
    return JSON.stringify(value, (_key, item) => (typeof item === "bigint" ? `${item}n` : item instanceof Map ? [...item.entries()] : (item as unknown)));
}

describe("UNIT nativeDecode — RulesIndex over the rules-index golden", () => {
    it("decodes the discovery listing, including the fields a summary needs", () => {
        const index = decodeRulesIndex(rulesGolden("rules-index"));
        expect(index.rootLabel).toBe("tree");
        expect(index.editable).toBe(true);
        expect(index.truncated).toBe(false);
        expect(index.warnings).toEqual([]);
        expect(index.files).toHaveLength(1);
        expect(index.files[0]).toEqual({
            id: "import/2026/bank.csv.rules",
            label: "bank",
            revision: "807-cdb071b43e7abbba",
            sizeBytes: 2055,
            parsed: true,
            account1: "assets:bank:checking",
            account2: "expenses:unknown",
            ifBlockCount: 5,
            editableBlockCount: 4,
            opaqueItemCount: 1,
            warnings: [],
        });
    });

    // `account1`/`account2` are `skip_serializing_if = "Option::is_none"`, so an
    // absent key means "this file declares neither" — a different fact from an
    // empty string, and one the file list renders differently.
    it("reads an absent account1/account2 as null rather than as an empty string", () => {
        const index = decodeRulesIndex({
            rootLabel: "fixtures",
            editable: false,
            truncated: false,
            files: [{id: "a.rules", label: "a", revision: "0-0", sizeBytes: 0, parsed: false, ifBlockCount: 0, editableBlockCount: 0, opaqueItemCount: 0}],
            warnings: ["one file was skipped"],
        });
        expect(index.files[0]).toMatchObject({account1: null, account2: null, parsed: false, warnings: []});
        expect(index.warnings).toEqual(["one file was skipped"]);
    });

    it("throws ApiShapeError when the files array is missing", () => {
        expect(() => decodeRulesIndex({rootLabel: "x", editable: true})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — RulesDocument over the rules-doc golden", () => {
    const raw = rulesGolden("rules-doc");

    it("decodes the document header and every settings entry with its item id", () => {
        const doc = decodeRulesDoc(raw);
        expect(doc.id).toBe("import/2026/bank.csv.rules");
        expect(doc.label).toBe("bank");
        expect(doc.revision).toBe("807-cdb071b43e7abbba");
        expect(doc.editable).toBe(true);
        expect(doc.newline).toBe("lf");
        expect(doc.warnings).toEqual([]);

        expect(doc.settings.dateFormat).toEqual({value: "%Y-%m-%d", itemId: 3});
        expect(doc.settings.skip).toEqual({value: 1, itemId: 1});
        expect(doc.settings.account1).toEqual({value: "assets:bank:checking", itemId: 5});
        expect(doc.settings.account2).toEqual({value: "expenses:unknown", itemId: 6});
        expect(doc.settings.currency).toEqual({value: "$", itemId: 4});
        expect(doc.settings.fields).toEqual({names: ["date", "description", "amount"], itemId: 2});
        // Absent settings are "the file does not say", which is NOT hledger's
        // default for them — choosing a default is a rendering decision.
        expect(doc.settings.separator).toBeNull();
        expect(doc.settings.source).toBeNull();
        expect(doc.settings.newestFirst).toBeNull();
    });

    it("decodes every item kind the wire can carry, in order", () => {
        const doc = decodeRulesDoc(raw);
        expect(doc.items.map((item) => item.kind)).toEqual([
            "trivia",
            "directive",
            "fields",
            "directive",
            "assignment",
            "assignment",
            "assignment",
            "ifBlock",
            "ifBlock",
            "ifBlock",
            "ifBlock",
            "opaque",
        ]);
        expect(doc.items.map((item) => item.id)).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);

        const trivia = doc.items[0];
        expect(trivia).toMatchObject({kind: "trivia", line: 1, lines: 13, truncated: false});
        expect(trivia?.kind === "trivia" && trivia.text).toContain("discovery MUST find");

        expect(doc.items[1]).toMatchObject({kind: "directive", name: "skip", value: "1"});
        expect(doc.items[2]).toMatchObject({kind: "fields", names: ["date", "description", "amount"]});
        expect(doc.items[5]).toMatchObject({kind: "assignment", field: "account1", value: "assets:bank:checking"});
    });

    it("reads a whole-record matcher's absent `field` as null, and a scoped one by name", () => {
        const doc = decodeRulesDoc(raw);
        expect(doc.items[7]).toMatchObject({
            kind: "ifBlock",
            layout: "inline",
            groups: [{matchers: [{field: null, pattern: "COFFEE"}]}],
            assignments: [{field: "account2", value: "expenses:food:coffee"}],
        });
        // A plain OR list is ONE MATCHER PER GROUP, not one group holding both:
        // the two readings differ in which rows the file matches, and only the
        // nesting says which one this file means.
        expect(doc.items[9]).toMatchObject({
            kind: "ifBlock",
            layout: "stacked",
            groups: [{matchers: [{field: "description", pattern: "SUPERMARKET"}]}, {matchers: [{field: "description", pattern: "GROCER"}]}],
            assignments: [
                {field: "account2", value: "expenses:food:groceries"},
                {field: "comment", value: "weekly shop"},
            ],
        });
    });

    // The AND is carried by NESTING, and this is the item that pins it: two
    // matchers inside ONE group, which is a different rule from the two-group
    // OR above and would decode identically under a flattened reading.
    it("reads an AND-group as two matchers inside one group", () => {
        expect(decodeRulesDoc(raw).items[10]).toMatchObject({
            kind: "ifBlock",
            layout: "stacked",
            groups: [
                {
                    matchers: [
                        {field: "description", pattern: "AIRLINE"},
                        {field: "amount", pattern: "^-"},
                    ],
                },
            ],
            assignments: [{field: "account2", value: "expenses:travel:airfare"}],
        });
    });

    // VERBATIM from the contract in `rules_api.rs` (`WireItemBody::IfBlock` /
    // `WireMatcherGroup`), not round-tripped through our own encoder — the same
    // discipline `importModel.test.ts` documents. A literal that was generated
    // from this decoder's own idea of the shape would agree with it by
    // construction and could never catch the engine renaming a key.
    it("decodes a multi-group block from the wire's own JSON", () => {
        const doc = decodeRulesDoc({
            id: "x.rules",
            label: "x",
            revision: "1-0",
            editable: true,
            newline: "lf",
            settings: {},
            items: [
                {
                    id: 0,
                    line: 1,
                    lines: 5,
                    kind: "ifBlock",
                    layout: "stacked",
                    groups: [
                        {
                            matchers: [
                                {field: "description", pattern: "AMAZON"},
                                {field: "card", pattern: "personal"},
                            ],
                        },
                        {matchers: [{pattern: "COSTCO"}]},
                    ],
                    assignments: [{field: "account2", value: "expenses:shopping:online"}],
                },
            ],
            warnings: [],
        });
        const block = doc.items[0];
        if (block?.kind !== "ifBlock") throw new Error("expected an ifBlock");
        expect(block.groups.map((group) => group.matchers.map((matcher) => [matcher.field, matcher.pattern]))).toEqual([
            [
                ["description", "AMAZON"],
                ["card", "personal"],
            ],
            [[null, "COSTCO"]],
        ]);
    });

    // VERBATIM from `WireItemBody::IfBlock` again, for the key the engine only
    // emits sometimes. Both halves matter: `"skip"` has to arrive as `"skip"`,
    // and an ABSENT key has to become `null` rather than `undefined` — the
    // engine omits it with `skip_serializing_if`, exactly as it omits a
    // whole-record matcher's `field`, and every rules file that predates this
    // feature sends blocks without it.
    it("decodes an if-block control word, and an absent one as null", () => {
        const wire = (item: Record<string, unknown>) => ({
            id: "x.rules",
            label: "x",
            revision: "1-0",
            editable: true,
            newline: "lf",
            settings: {},
            items: [
                {
                    id: 0,
                    line: 1,
                    lines: 2,
                    kind: "ifBlock",
                    layout: "inline",
                    groups: [{matchers: [{field: "description", pattern: "PENDING"}]}],
                    assignments: [],
                    ...item,
                },
            ],
            warnings: [],
        });

        expect(decodeRulesDoc(wire({control: "skip"})).items[0]).toMatchObject({kind: "ifBlock", control: "skip"});
        expect(decodeRulesDoc(wire({control: "end"})).items[0]).toMatchObject({kind: "ifBlock", control: "end"});
        expect(decodeRulesDoc(wire({})).items[0]).toMatchObject({kind: "ifBlock", control: null});

        // A third control word would mean the engine grew one. Rendering that
        // block as "imports as usual" would hide an instruction to drop rows,
        // so it is refused instead.
        expect(() => decodeRulesDoc(wire({control: "halt"}))).toThrow(ApiShapeError);
    });

    // Flattening `groups` into a matcher list would turn an AND into an OR —
    // the rule would start matching either condition instead of both — so a
    // body without the nesting is refused rather than read the old way.
    it("refuses an ifBlock that sends a flat matcher list instead of groups", () => {
        const items = (raw as {items: Record<string, unknown>[]}).items;
        const flattened = {...items[7], groups: undefined, matchers: [{pattern: "COFFEE"}]};
        expect(() => decodeRulesDoc({...(raw as object), items: [flattened]})).toThrow(ApiShapeError);
        expect(() => decodeRulesDoc({...(raw as object), items: [{...items[7], groups: [{}]}]})).toThrow(ApiShapeError);
    });

    it("carries an opaque construct's reason, label and raw text", () => {
        const opaque = decodeRulesDoc(raw).items[11];
        expect(opaque).toMatchObject({kind: "opaque", reason: "ifTable", label: "if,account2,comment", truncated: false});
        expect(opaque?.kind === "opaque" && opaque.text).toContain("ATM WITHDRAWAL,assets:cash,cash out");
    });

    // An item whose shape the decoder invented would be echoed back to the
    // engine under an id it has no right to claim, so refusing to open the
    // document is the honest failure.
    it("throws on an unknown item kind rather than inventing a carry-through", () => {
        const doc = raw as {items: unknown[]};
        const mutated = {...doc, items: [...doc.items, {id: 12, line: 60, lines: 1, kind: "somethingNew"}]};
        expect(() => decodeRulesDoc(mutated)).toThrow(ApiShapeError);
    });

    it("throws on an unknown opaque reason, layout or newline", () => {
        expect(() => decodeRulesDoc({...(raw as object), newline: "cr"})).toThrow(ApiShapeError);
        const items = (raw as {items: Record<string, unknown>[]}).items;
        expect(() => decodeRulesDoc({...(raw as object), items: [{...items[11], reason: "somethingNew"}]})).toThrow(ApiShapeError);
        expect(() => decodeRulesDoc({...(raw as object), items: [{...items[7], layout: "table"}]})).toThrow(ApiShapeError);
    });

    it("decodes an anchored warning, and one about the file as a whole", () => {
        const doc = decodeRulesDoc({
            ...(raw as object),
            warnings: [
                {itemId: 2, line: 15, message: "hledger requires at least two comma-separated field names"},
                {line: 0, message: "this file has no date field"},
            ],
        });
        expect(doc.warnings[0]).toEqual({itemId: 2, line: 15, message: "hledger requires at least two comma-separated field names"});
        expect(doc.warnings[1]).toEqual({itemId: null, line: 0, message: "this file has no date field"});
    });
});

describe("UNIT nativeDecode — RulesPreview", () => {
    // Literal, not a golden: the preview route has no committed body (its rows
    // come from a CSV, not from the journal). These are the exact bytes the
    // engine answered for fixtures/rules/tree/import/2026/bank.csv.
    it("decodes an available preview, header and sample rows included", () => {
        const preview = decodeRulesPreview({
            available: true,
            dataLabel: "bank.csv",
            separator: ",",
            header: ["Date", "Description", "Amount"],
            rows: [["2026-01-03", "COFFEE HOUSE", "-6.45"]],
            columns: 3,
            truncated: false,
        });
        expect(preview.available).toBe(true);
        expect(preview.reason).toBeNull();
        expect(preview.dataLabel).toBe("bank.csv");
        expect(preview.header).toEqual(["Date", "Description", "Amount"]);
        expect(preview.rows).toEqual([["2026-01-03", "COFFEE HOUSE", "-6.45"]]);
        expect(preview.columns).toBe(3);
    });

    // A refusal is a VALUE, not an error: "your `source` is a shell command we
    // will not run" is information the mapping panel shows.
    it("decodes a refusal with its typed reason and no header", () => {
        const preview = decodeRulesPreview({
            available: false,
            reason: "sourceIsCommand",
            dataLabel: "piped",
            separator: ",",
            rows: [],
            columns: 0,
            truncated: false,
        });
        expect(preview).toMatchObject({available: false, reason: "sourceIsCommand", header: null, rows: [], columns: 0});
    });

    it("throws on a reason it does not know rather than reporting `no reason`", () => {
        expect(() => decodeRulesPreview({available: false, reason: "somethingNew", separator: ",", rows: [], columns: 0})).toThrow(ApiShapeError);
    });

    it("throws when rows is missing", () => {
        expect(() => decodeRulesPreview({available: true, separator: ","})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — journal identity (which ledger is on screen)", () => {
    /** The metadata every `/api/journal` body carries, minimal. */
    const META = {reportStyles: {}, dominantCommodity: "$", txnCount: 0, firstDate: null, lastDate: null, accounts: {}, generation: "g-1"};
    const DECODED_META = {
        reportStyles: new Map(),
        dominantCommodity: "$",
        money: new Set(),
        txnCount: 0,
        firstDate: null,
        lastDate: null,
        accounts: new Map(),
        generation: "g-1",
        outsideFiles: [],
        reloadError: null,
        closedAccounts: new Map(),
        reconciled: false,
    };

    it("reads closedAccounts as account → date, dropping a non-date, and absent as none", () => {
        const info = decodeJournalInfo({...META, closedAccounts: {"assets:old-bank": "2025-06-30", "assets:odd": "soon"}});
        expect([...info.closedAccounts]).toEqual([["assets:old-bank", "2025-06-30"]]);
        expect(decodeJournalInfo(META).closedAccounts.size).toBe(0);
    });

    it("decodes the engine's title and the bare journal file name", () => {
        expect(decodeJournalInfo({title: "Acme Books", file: "2026.journal", ...META})).toEqual({
            title: "Acme Books",
            file: "2026.journal",
            commodityStyles: new Map(),
            ...DECODED_META,
        });
    });

    it("decodes declared commodity styles, skipping junk entries instead of failing the title", () => {
        const info = decodeJournalInfo({
            ...META,
            title: "Acme Books",
            file: "2026.journal",
            commodityStyles: {
                $: {ascommodityside: "L", ascommodityspaced: false, asdecimalmark: ".", asdigitgroups: [",", [3]], asprecision: 2, asrounding: "NoRounding"},
                JUNK: "not a style",
            },
        });
        expect(info.title).toBe("Acme Books");
        expect(info.commodityStyles).toEqual(new Map([["$", {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]}]]));
        expect(decodeJournalInfo({...META, title: null, file: null, commodityStyles: []}).commodityStyles.size).toBe(0);
    });

    it("reads null and absent title/file alike as `the engine derived none`", () => {
        expect(decodeJournalInfo({...META, title: null, file: null})).toMatchObject({title: null, file: null});
        expect(decodeJournalInfo({...META})).toMatchObject({title: null, file: null});
        expect(decodeJournalInfo({...META, title: "Acme Books"})).toMatchObject({title: "Acme Books", file: null});
    });

    it("decodes the engine's display metadata and account classes", () => {
        const info = decodeJournalInfo({
            ...META,
            reportStyles: {
                AAPL: {ascommodityside: "R", ascommodityspaced: true, asdecimalmark: ".", asdigitgroups: null, asprecision: 4, asrounding: "NoRounding"},
            },
            dominantCommodity: "EUR",
            txnCount: 3,
            firstDate: "2026-01-05",
            lastDate: "2026-03-01",
            accounts: {
                "assets:bank": {type: "cash", typeDeclared: true, term: null, termGuessed: false},
                "liabilities:mortgage": {type: "liability", typeDeclared: false, term: "noncurrent", termGuessed: true},
                cogs: {type: null, typeDeclared: false, term: null, termGuessed: false},
            },
        });
        expect(info.reportStyles.get("AAPL")).toEqual({side: "R", spaced: true, precision: 4, decimalPoint: ".", digitGroups: null});
        expect([info.dominantCommodity, info.txnCount, info.firstDate, info.lastDate]).toEqual(["EUR", 3, "2026-01-05", "2026-03-01"]);
        expect(info.accounts.get("assets:bank")).toEqual({type: "cash", typeDeclared: true, term: null, termGuessed: false});
        expect(info.accounts.get("liabilities:mortgage")).toEqual({type: "liability", typeDeclared: false, term: "noncurrent", termGuessed: true});
        expect(info.accounts.get("cogs")?.type).toBeNull();
    });

    it("requires the metadata — a renamed field must not read as `nothing to say`", () => {
        for (const missing of ["dominantCommodity", "txnCount", "accounts", "generation"]) {
            const body: Record<string, unknown> = {...META};
            delete body[missing];
            expect(() => decodeJournalInfo(body), `without ${missing}`).toThrow(ApiShapeError);
        }
        expect(() => decodeJournalInfo({...META, accounts: {a: {type: "assets"}}})).toThrow(ApiShapeError);
        expect(() => decodeJournalInfo({...META, accounts: {a: {type: "liability", term: "long"}}})).toThrow(ApiShapeError);
    });

    it("decodes the files read outside the folder, leniently (issue #157)", () => {
        expect(decodeJournalInfo({...META, outsideFiles: ["../shared/rules.journal", "shared.journal"]}).outsideFiles).toEqual([
            "../shared/rules.journal",
            "shared.journal",
        ]);
        // An older engine sends none; junk is a quiet notice gone, never a failed load.
        expect(decodeJournalInfo({...META}).outsideFiles).toEqual([]);
        expect(decodeJournalInfo({...META, outsideFiles: "../x.journal"}).outsideFiles).toEqual([]);
        expect(decodeJournalInfo({...META, outsideFiles: [7, "/Volumes/Shared/x.journal", null]}).outsideFiles).toEqual(["/Volumes/Shared/x.journal"]);
    });

    it("decodes why the last re-read failed, leniently", () => {
        const reloadError = {message: "malformed amount", file: "main.journal", line: 7};
        expect(decodeJournalInfo({...META, reloadError}).reloadError).toEqual(reloadError);
        expect(decodeJournalInfo({...META, reloadError: {message: "file not found"}}).reloadError).toEqual({message: "file not found", file: null, line: null});
        // An older engine, or one whose last re-read worked, sends none.
        expect(decodeJournalInfo({...META}).reloadError).toBeNull();
        expect(decodeJournalInfo({...META, reloadError: {line: 7}}).reloadError).toBeNull();
    });

    it("decodes the money a chart leads with, leniently", () => {
        expect([...decodeJournalInfo({...META, money: ["$", "₹"]}).money]).toEqual(["$", "₹"]);
        // An older engine sends none, and a chart then draws the most figures.
        expect(decodeJournalInfo({...META}).money.size).toBe(0);
        expect([...decodeJournalInfo({...META, money: ["€", 7, null]}).money]).toEqual(["€"]);
    });

    it("throws rather than labelling the screen with whatever a non-string stringifies to", () => {
        // The whole feature is "say WHICH ledger this is", so a title of
        // `"[object Object]"` or `"7"` would be worse than no title at all.
        expect(() => decodeJournalInfo({...META, title: {name: "Acme"}, file: "2026.journal"})).toThrow(ApiShapeError);
        expect(() => decodeJournalInfo({...META, title: "Acme Books", file: 7})).toThrow(ApiShapeError);
    });

    it("throws on a body that is not an object at all", () => {
        // What a non-engine server on the same port answers with — an HTML page
        // is caught earlier as `NativeApiUnavailableError`, but a bare JSON
        // string or array reaches here.
        expect(() => decodeJournalInfo(null)).toThrow(ApiShapeError);
        expect(() => decodeJournalInfo("Acme Books")).toThrow(ApiShapeError);
        // `typeof [] === "object"`, and `[].title` is undefined — an array used
        // to be absorbed as {title: null, file: null}, an answer no engine gave.
        expect(() => decodeJournalInfo([])).toThrow(ApiShapeError);
        expect(() => decodeJournalInfo(["Acme Books"])).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — QuickBooks Journal preview (qb_journal_api.rs)", () => {
    // No `fixtures/native/v1/*.json` golden for this route (it is not replayed
    // against `fixtures/sample.journal` — see that helper's own doc comment on
    // why the import-rules goldens live elsewhere too), so this is hand-written
    // literal wire JSON, matching `WireQbPreview` field for field.
    const PREVIEW = {
        stageId: "abc123",
        transactionCount: 2,
        postingCount: 4,
        dateFormat: {format: "%m/%d/%Y", ambiguous: false},
        unmappedAccounts: ["Riverbank BUSINESS CHECKING (0002)", "3000 Member Equity"],
        sample: [
            {
                id: "441",
                date: "2026-01-05",
                description: "Deposit",
                postings: ["Riverbank BUSINESS CHECKING (0002)  1000.00", "3000 Member Equity  -1000.00"],
            },
        ],
        idMatches: null,
    };

    it("decodes the parsed groups and which accounts are unmapped", () => {
        // An engine that predates review sends no `review`: read as none; one
        // that predates QIF sends no source: QuickBooks.
        expect(decodeQbPreview(PREVIEW)).toEqual({
            ...PREVIEW,
            source: "quickbooks-journal",
            sourceLabel: "QuickBooks",
            suggestedAccounts: {},
            review: null,
            fill: null,
            similar: 0,
            refused: null,
            // An engine that predates keeping QuickBooks names only ever renamed.
            mode: "rename",
            defaultMode: "rename",
            canKeep: false,
            accountList: null,
            keep: null,
            listTypes: {},
            // One that refused a file with an unreadable record has none to list.
            problemCount: 0,
            problems: [],
            reconciled: [],
            reconciledNotes: [],
            // One that predates the names' own rows, or the check that all of it arrives, sends neither.
            sources: [],
            arrival: null,
        });
    });

    it("decodes the naming mode, keep mode's plan, the Account List and its types", () => {
        const decoded = decodeQbPreview({
            ...PREVIEW,
            mode: "keep",
            defaultMode: "keep",
            canKeep: true,
            accountList: {fileName: "account-list.xlsx", accounts: 49, unused: ["1310 Prepaid Insurance"], missing: []},
            keep: {
                accounts: [
                    {
                        source: "6000 Sales and Marketing",
                        name: "6000 Sales and Marketing",
                        parentOnly: true,
                        type: "X",
                        typeSource: "list",
                        qbType: "Expenses",
                        detailType: null,
                        tags: [{name: "kpi", value: "sales-marketing"}],
                        note: "",
                    },
                ],
                declared: [{source: "A", name: "A", addTags: [], differs: "declared L"}],
                aliased: 2,
                sanitized: [{from: "(Legacy) Petty Cash", to: "Legacy Petty Cash"}],
            },
            listTypes: {"3000 Member Equity": {type: "E", qbType: "Equity", detailType: "Owner's Equity", tags: [], note: "Owners"}},
        });
        expect(decoded.mode).toBe("keep");
        expect(decoded.canKeep).toBe(true);
        expect(decoded.accountList?.unused).toEqual(["1310 Prepaid Insurance"]);
        expect(decoded.keep?.accounts[0]?.typeSource).toBe("list");
        expect(decoded.keep?.accounts[0]?.tags).toEqual([{name: "kpi", value: "sales-marketing"}]);
        expect(decoded.keep?.declared[0]?.differs).toBe("declared L");
        expect(decoded.keep?.sanitized).toEqual([{from: "(Legacy) Petty Cash", to: "Legacy Petty Cash"}]);
        expect(decoded.listTypes["3000 Member Equity"]?.note).toBe("Owners");
        expect(() => decodeQbPreview({...PREVIEW, mode: "sideways"})).toThrow(/mode/);
        expect(() => decodeQbPreview({...PREVIEW, keep: {accounts: [{source: "a", name: "a", typeSource: "guess"}]}})).toThrow(/typeSource/);
    });

    it("decodes the suggested journal accounts, and refuses a non-string suggestion", () => {
        const suggested = {"1000 Checking": "assets:bank:1000 Checking"};
        expect(decodeQbPreview({...PREVIEW, suggestedAccounts: suggested}).suggestedAccounts).toEqual(suggested);
        expect(() => decodeQbPreview({...PREVIEW, suggestedAccounts: {"1000 Checking": 7}})).toThrow(ApiShapeError);
        expect(() => decodeQbPreview({...PREVIEW, suggestedAccounts: ["x"]})).toThrow(ApiShapeError);
    });

    it("decodes the records that can't be read, on the preview and on the commit's answer", () => {
        const problem = {line: 11, account: "Checking", text: "T-41.10\nPHardware", reason: "no date"};
        const listed = {problemCount: 250, problems: [problem, {...problem, account: null}]};
        expect(decodeQbPreview({...PREVIEW, ...listed})).toMatchObject(listed);
        const commit = {imported: 1, updated: 0, idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0}, ordering: {inOrder: true, files: []}};
        expect(decodeQbCommitResult({...commit, ...listed})).toMatchObject(listed);
        expect(() => decodeQbPreview({...PREVIEW, problems: [without(problem, "reason")]})).toThrow(ApiShapeError);
        expect(() => decodeQbPreview({...PREVIEW, problems: "three"})).toThrow(ApiShapeError);
    });

    it("decodes what the file says is reconciled, in words", () => {
        const marks = {
            reconciled: [{account: "assets:checking", message: "Checking: reconciled through Jan 12, 2026."}],
            reconciledNotes: ["One mark is lost."],
        };
        const said = {
            reconciled: [{account: "assets:checking", sources: [], through: null, balance: null, message: "Checking: reconciled through Jan 12, 2026."}],
            reconciledNotes: ["One mark is lost."],
        };
        expect(decodeQbPreview({...PREVIEW, ...marks})).toMatchObject(said);
        const commit = {imported: 1, updated: 0, idMatches: {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0}, ordering: {inOrder: true, files: []}};
        expect(decodeQbCommitResult({...commit, ...marks})).toMatchObject(said);
        expect(() => decodeQbPreview({...PREVIEW, reconciled: [{account: "assets:checking"}]})).toThrow(ApiShapeError);
        expect(() => decodeQbPreview({...PREVIEW, reconciledNotes: "one"})).toThrow(ApiShapeError);
    });

    it("decodes the whole-book source a QIF preview names", () => {
        const qif = decodeQbPreview({...PREVIEW, source: "qif", sourceLabel: "QIF"});
        expect(qif.source).toBe("qif");
        expect(qif.sourceLabel).toBe("QIF");
        expect(() => decodeQbPreview({...PREVIEW, source: 7})).toThrow(ApiShapeError);
    });

    it("decodes idMatches once every account resolves — null while any account is still unmapped", () => {
        const resolved = {...PREVIEW, unmappedAccounts: [], idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0}};
        expect(decodeQbPreview(resolved).idMatches).toEqual({new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0});
        expect(decodeQbPreview(PREVIEW).idMatches).toBeNull();
    });

    it("decodes a conflicting row's field-by-field disagreements — reusing the CSV path's own shape", () => {
        const withConflict = {
            ...PREVIEW,
            unmappedAccounts: [],
            idMatches: {
                new: 0,
                unchanged: 1,
                conflicting: [{id: "612", diffs: [{field: "description", existing: "old", incoming: "new"}]}],
                conflictingTotal: 1,
            },
        };
        // An older engine sends neither the journal row nor the choice: no index, nothing to replace.
        expect(decodeQbPreview(withConflict).idMatches?.conflicting).toEqual([
            {id: "612", index: null, date: "", description: "", updatable: false, diffs: [{field: "description", existing: "old", incoming: "new"}]},
        ]);
    });

    it("decodes the journal row a conflict names and whether it can take the export's version", () => {
        const conflict = {id: "612", index: 14, date: "2025-11-17", description: "Ridgeline", updatable: true, diffs: []};
        const withConflict = {...PREVIEW, unmappedAccounts: [], idMatches: {new: 0, unchanged: 0, conflicting: [conflict], conflictingTotal: 1}};
        expect(decodeQbPreview(withConflict).idMatches?.conflicting[0]).toEqual(conflict);
        const broken = {...withConflict, idMatches: {...withConflict.idMatches, conflicting: [{...conflict, index: -1}]}};
        expect(() => decodeQbPreview(broken)).toThrow(ApiShapeError);
    });

    it("throws on a body missing a required field", () => {
        expect(() => decodeQbPreview(without(PREVIEW, "stageId"))).toThrow(ApiShapeError);
        expect(() => decodeQbPreview(without(PREVIEW, "dateFormat"))).toThrow(ApiShapeError);
        expect(() => decodeQbPreview(without(PREVIEW, "transactionCount"))).toThrow(ApiShapeError);
    });

    it("throws on a body that is not an object", () => {
        expect(() => decodeQbPreview(null)).toThrow(ApiShapeError);
        expect(() => decodeQbPreview("nope")).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — a whole-book file's names", () => {
    const NAME = {
        name: "Checking",
        role: "account",
        kind: "bank",
        group: "accounts",
        check: null,
        description: null,
        entries: 40,
        firstDate: "2019-01-02",
        lastDate: "2025-06-03",
        total: "12.00",
        account: "assets:bank:checking",
        answeredBy: "mapping",
        statement: {date: "2025-05-31", balance: "10.00"},
    };
    const PREVIEW = {
        stageId: "s1",
        mode: "rename",
        defaultMode: "rename",
        canKeep: false,
        transactionCount: 1,
        postingCount: 2,
        dateFormat: {format: "%m/%d/%Y", ambiguous: false},
        unmappedAccounts: [],
        suggestedAccounts: {},
        sample: [],
        idMatches: null,
    };
    const names = (source: object) => decodeQbPreview({...PREVIEW, sources: [source]}).sources;

    it("decodes a name, and one a source says nothing about", () => {
        expect(names(NAME)).toEqual([NAME]);
        const bare = {name: "3000", group: "check", entries: 1};
        expect(names(bare)[0]).toMatchObject({role: null, kind: null, check: null, account: null, statement: null, firstDate: ""});
    });

    it("refuses a kind, role or group it has no words for", () => {
        for (const over of [{kind: "crypto"}, {role: "guest"}, {group: "later"}]) expect(() => names({...NAME, ...over})).toThrow(ApiShapeError);
    });

    it("decodes a few entries of a name, and a page of the records that can't be read", () => {
        const example = {date: "2025-06-03", payee: "Fernwood Dairy", memo: null, number: "1024", amount: "-4.00", others: ["Groceries"]};
        expect(decodeSourceExamples({examples: [example]})).toEqual([example]);
        const problem = {id: "a", line: 3, account: null, text: "T-4", reason: "no date", fix: "date", amount: "-4", reconciled: true};
        expect(decodeQbProblemPage({problemCount: 9, problems: [problem]})).toEqual({problemCount: 9, problems: [problem]});
    });
});

describe("UNIT nativeDecode — QuickBooks Journal commit result", () => {
    const COMMIT = {
        imported: 2,
        updated: 1,
        idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
        ordering: {
            inOrder: false,
            files: [{journalId: "2026/2026.journal", inOrder: false, moves: [{date: "2026-01-05", description: "Deposit", fromLine: 10, toLine: 4}]}],
        },
    };

    it("decodes what was written and the per-file ordering", () => {
        expect(decodeQbCommitResult(COMMIT)).toEqual({
            ...COMMIT,
            updatedIds: [],
            ordering: {...COMMIT.ordering, sorted: 0},
            overrides: 0,
            journalEdited: 0,
            problemCount: 0,
            problems: [],
            reconciled: [],
            reconciledNotes: [],
            arrival: null,
            arrivalFailed: null,
            balances: [],
            filled: null,
            same: 0,
            leftOut: [],
        });
    });

    it("decodes the count of what arrived, why it couldn't be made, and each account's balance", () => {
        const tally = {inFile: 3, inBooks: 2, joined: 0, skipped: 0, missing: 1};
        const arrival = {
            transactions: tally,
            notes: tally,
            checkNumbers: tally,
            classes: tally,
            missing: [{part: "note", line: 12, text: "spring order", date: "2025-06-03", payee: "Fernwood Dairy", earlier: false}],
            missingTotal: 1,
            missingEarlier: 0,
            leftOut: [{section: "Payee", code: "A", lines: [3, 4], reason: "address"}],
        };
        const balances = [{names: ["Checking"], account: "assets:bank:checking", balance: "$12.00", cashOnly: true}];
        const decoded = decodeQbCommitResult({...COMMIT, arrival, arrivalFailed: "gone", balances});
        expect(decoded).toMatchObject({arrival, arrivalFailed: "gone", balances});
        expect(() => decodeQbCommitResult({...COMMIT, arrival: {...arrival, missing: [{...arrival.missing[0], part: "colour"}]}})).toThrow(ApiShapeError);
        expect(() => decodeQbCommitResult({...COMMIT, arrival: without(arrival, "missingTotal")})).toThrow(ApiShapeError);
    });

    it("decodes which ids were replaced, none from an engine that does not say", () => {
        expect(decodeQbCommitResult({...COMMIT, updatedIds: ["441"]}).updatedIds).toEqual(["441"]);
        expect(() => decodeQbCommitResult({...COMMIT, updatedIds: [7]})).toThrow(ApiShapeError);
    });

    it("decodes how many transactions the automatic sort moved, 0 from an engine that does not say", () => {
        const sorted = {...COMMIT, ordering: {inOrder: true, files: [], sorted: 3}};
        expect(decodeQbCommitResult(sorted).ordering.sorted).toBe(3);
        expect(decodeQbCommitResult(COMMIT).ordering.sorted).toBe(0);
    });

    it("idMatches is REQUIRED here, unlike the preview's nullable copy — an absent value is a broken contract", () => {
        expect(() => decodeQbCommitResult(without(COMMIT, "idMatches"))).toThrow(ApiShapeError);
    });

    it("ignores the git report an older engine still sends", () => {
        expect(decodeQbCommitResult({...COMMIT, git: {committed: true, paths: [], skipped: []}})).not.toHaveProperty("git");
    });

    it("throws on a body missing the ordering report", () => {
        expect(() => decodeQbCommitResult(without(COMMIT, "ordering"))).toThrow(ApiShapeError);
    });

    it("throws on a body missing the updated count", () => {
        expect(() => decodeQbCommitResult(without(COMMIT, "updated"))).toThrow(ApiShapeError);
    });

    it("throws on a body that is not an object", () => {
        expect(() => decodeQbCommitResult(null)).toThrow(ApiShapeError);
    });
});

// The `POST /api/projections/run` response, mirroring `WireProjection` in
// `crates/ledgeline-server/src/projections_api.rs`. Hand-written for the reason
// the DECODERS entry below gives — the route carries its scenario in a request
// body and so cannot be replayed from the URI manifest.
//
// One $4200 monthly rent line over `fixtures/sample.journal`, with a runway and
// a warning present deliberately — both are nullable/empty in the common case,
// and a sweep over a body where they were absent would prove nothing about them.
//
// The income statement and cash flow statement ARE the Reports tab's wire types,
// so they are the real goldens of those types rather than literals:
// the sweep then reaches every key of them through this decoder too. The
// balance sheet's columns are the one new shape, and are written out.
const month = (key: string, from: string, to: string, label: string) => ({key, label, from, to});
const PROJECTION_RUN = {
    buckets: ["2026-08", "2026-09"],
    lookback: ["2026-07"],
    actualsEnd: "2026-08-01",
    projectedFrom: 1,
    balanceSheet: {
        columns: [
            month("2026-07", "2026-07-01", "2026-07-31", "Jul 2026"),
            month("2026-08", "2026-08-01", "2026-08-31", "Aug 2026"),
            month("2026-09", "2026-09-01", "2026-09-30", "Sep 2026"),
        ],
        base: "$",
        value: "market",
        sections: [
            {
                kind: "assets",
                title: "Assets",
                groups: [
                    {
                        name: "Cash and cash equivalents",
                        source: "type",
                        term: "current",
                        rows: [
                            {
                                kind: "account",
                                label: "Checking",
                                account: "assets:bank:checking",
                                level: 0,
                                amount: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {}],
                            },
                        ],
                        total: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {}],
                    },
                ],
                subsections: [{term: "current", heading: "Current", label: "Total current assets", total: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {}]}],
                total: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {}],
            },
            {kind: "liabilities", title: "Liabilities", groups: [], subsections: [], total: [{}, {}, {$: dec(340000, 2)}]},
            {
                kind: "equity",
                title: "Equity",
                groups: [
                    {
                        name: "Retained earnings",
                        source: "computed",
                        term: null,
                        rows: [],
                        total: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {$: dec(-340000, 2)}],
                    },
                ],
                subsections: [],
                total: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {$: dec(-340000, 2)}],
            },
        ],
        netWorth: [{$: dec(500000, 2)}, {$: dec(80000, 2)}, {$: dec(-340000, 2)}],
        check: [{}, {}, {}],
        balanced: [true, true, false],
        meta: {unpriced: ["GLD"]},
    },
    incomeStatement: golden("incomestatement-grouped-monthly"),
    cashFlow: golden("cashflow"),
    defaults: {
        cash: "assets:bank:checking",
        gains: "equity:unrealized gains",
        lines: {"rule:0": "assets:bank:checking"},
        events: {legal: "assets:bank:savings"},
    },
    unusual: [
        {
            account: "liabilities:mortgage",
            commodity: "$",
            kind: "high",
            projected: dec(1850000, 2),
            usual: dec(185000, 2),
            months: 12,
            groups: ["rule:3"],
        },
        {
            account: "expenses:insurance",
            commodity: "$",
            kind: "doubled",
            projected: dec(24000, 2),
            usual: dec(12000, 2),
            months: 12,
            groups: ["rule:4", "rule:5"],
        },
    ],
    rates: [
        {group: "rule:0", line: "salary", firesPerYear: 26, perMonth: dec(866667, 2)},
        {group: "rule:3", line: "mortgage", firesPerYear: 12, perMonth: dec(1850000, 2)},
    ],
    cash: {opening: {$: dec(500000, 2)}, values: [{$: dec(80000, 2)}, {$: dec(-340000, 2)}], history: [{$: dec(450000, 2)}]},
    runway: {bucket: 1, label: "Sep 2026", date: "2026-09-30", periods: 2},
    // The per-row asset attribution, which the Balance
    // column and the net-worth breakdown read. Two rows, and the second is
    // OVERRIDDEN — `journalOpening` and `opening` are equal on every row
    // without one, so a body where they all agreed would prove nothing about
    // the field the whole column exists for.
    assets: [
        {
            group: "rule:1",
            account: "assets:brokerage",
            journalOpening: {$: dec(51230000, 2)},
            opening: {$: dec(51230000, 2)},
            growth: {$: dec(3586100, 2)},
        },
        {
            group: "rule:2",
            account: "assets:house",
            journalOpening: {$: dec(51230000, 2)},
            opening: {$: dec(64000000, 2)},
            growth: {$: dec(1920000, 2)},
        },
    ],
    warnings: ["'every weekday' is not a recurrence this projection can enumerate"],
    // Both present (a run asked for them), so the sweep reaches their keys.
    // `accounts` is a period report in Change mode: row totals and a grand total.
    accounts: {
        buckets: ["2026-07", "2026-08", "2026-09"],
        periods: [
            {key: "2026-07", label: "Jul 2026", start: "2026-07-01", end: "2026-07-31"},
            {key: "2026-08", label: "Aug 2026", start: "2026-08-01", end: "2026-08-31"},
            {key: "2026-09", label: "Sep 2026", start: "2026-09-01", end: "2026-09-30"},
        ],
        sections: [
            {
                section: "expenses",
                reading: "change",
                rows: [
                    {
                        account: "expenses:rent",
                        depth: 2,
                        values: [{}, {$: dec(420000, 2)}, {$: dec(420000, 2)}],
                        summary: {$: dec(840000, 2)},
                    },
                ],
                totals: [{}, {$: dec(420000, 2)}, {$: dec(420000, 2)}],
                summary: {$: dec(840000, 2)},
            },
        ],
    },
    // One generated transaction, in the journal view's own row shape.
    journal: {
        total: 1,
        truncated: false,
        entries: [
            {
                origin: {kind: "rule", key: "rule:0"},
                haystack: "projection\ngenerated-transaction: ~ monthly\nexpenses:rent\n$4,200.00\n$",
                txn: {
                    index: 401,
                    date: "2026-08-01",
                    status: "unmarked",
                    code: "",
                    description: "projection",
                    comment: "generated-transaction: ~ monthly",
                    tags: [
                        ["generated-transaction", "~ monthly"],
                        ["_generated-transaction", "~ monthly"],
                    ],
                    postings: [
                        {
                            account: "expenses:rent",
                            amounts: [
                                {
                                    commodity: "$",
                                    qty: {m: "420000", p: 2},
                                    style: {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]},
                                },
                            ],
                            status: "unmarked",
                            comment: "",
                            tags: [],
                        },
                    ],
                    flags: [],
                },
            },
        ],
    },
};

// The `compare` block: two actual months, then the same two as
// projected, built from the statements above by picking columns. Every array
// that runs per column is re-picked, and a picked column in the second block
// gets its key prefixed `projected:` as the engine prefixes it.
// `amount` is the balance sheet outline row's per-column figure.
const COLUMN_ARRAYS = new Set(["buckets", "columns", "periods", "values", "own", "inclusive", "amount", "total", "totals", "netWorth", "check", "balanced"]);
function pickColumns(raw: unknown, width: number, pick: number[]): unknown {
    const prefixed = (column: unknown, at: number): unknown => {
        if (at < pick.length / 2) return column;
        if (typeof column === "string") return `projected:${column}`;
        if (typeof column === "object" && column !== null && "key" in column) {
            return {...column, key: `projected:${String((column as {key: unknown}).key)}`};
        }
        return column;
    };
    const walk = (node: unknown, key: string | null): unknown => {
        if (Array.isArray(node)) {
            if (key !== null && COLUMN_ARRAYS.has(key) && node.length === width) {
                const keyed = key === "buckets" || key === "columns" || key === "periods";
                return pick.map((index, at) => (keyed ? prefixed(node[index], at) : walk(node[index], null)));
            }
            return node.map((item) => walk(item, null));
        }
        if (typeof node === "object" && node !== null) {
            return Object.fromEntries(Object.entries(node).map(([k, v]) => [k, walk(v, k)]));
        }
        return node;
    };
    return walk(raw, null);
}
const COMPARE = {
    from: "2026-08-01",
    actualsEnd: "2026-10-01",
    columns: 2,
    cash: {
        opening: {$: dec(500000, 2)},
        actual: [{$: dec(80000, 2)}, {$: dec(-340000, 2)}],
        projected: [{$: dec(90000, 2)}, {$: dec(-300000, 2)}],
    },
    balanceSheet: pickColumns(PROJECTION_RUN.balanceSheet, 3, [1, 2, 1, 2]),
    incomeStatement: pickColumns(PROJECTION_RUN.incomeStatement, 7, [5, 6, 5, 6]),
    cashFlow: pickColumns(PROJECTION_RUN.cashFlow, 3, [1, 2, 1, 2]),
    accounts: pickColumns(PROJECTION_RUN.accounts, 3, [1, 2, 1, 2]),
    journal: PROJECTION_RUN.journal,
    warnings: ["the actual periods are valued in $ and the projection would have valued in EUR"],
};
Object.assign(PROJECTION_RUN, {compare: COMPARE});

/**
 * `GET /api/projections` — the scenario picker's list.
 *
 * Inline rather than a golden for the reason `PROJECTION_RUN` is: the listing
 * describes a DIRECTORY TREE, and `fixtures/native/v1` is replayed against
 * `fixtures/sample.journal` by `native_wire_golden.rs`, whose manifest and
 * directory must agree exactly. A committed golden of this route would pin
 * whatever files happened to be beside that fixture.
 *
 * Both groups are present, and both an included file and a writable one, because
 * `writable` is the field that carries the no-save rule and a body where every file
 * agreed would prove nothing about it.
 */
const PROJECTION_INDEX = {
    rootLabel: "ledger",
    editable: true,
    truncated: false,
    files: [
        {
            id: "plans/projection-series-a.journal",
            label: "series-a",
            name: "Series A with a hiring ramp",
            created: "2026-09-18",
            updated: "2026-09-20",
            isProjection: true,
            sizeBytes: 812,
            writable: true,
            isDefault: true,
        },
        {
            id: "budget.journal",
            label: "budget",
            name: null,
            created: null,
            updated: null,
            isProjection: false,
            sizeBytes: 240,
            writable: false,
            isDefault: false,
        },
    ],
    directories: ["", "plans"],
    warnings: ["notes.journal is a symbolic link and was skipped"],
};

/**
 * `PUT /api/projections/default`. Inline for the reason
 * `PROJECTION_INDEX` is: it describes writes to a directory tree, which no URI
 * manifest can replay.
 */
const DEFAULT_CHANGE = {
    changed: [
        {id: "projection-a.journal", before: "880-aa11", after: "854-bb22", isDefault: false},
        {id: "projection-b.journal", before: "300-cc33", after: "326-dd44", isDefault: true},
    ],
};

/** `GET`/`PUT /api/projections/{*id}` — one file, read as a scenario. */
const SCENARIO_FILE = {
    id: "plans/projection-series-a.journal",
    label: "series-a",
    revision: "812-9f2c1a",
    writable: true,
    // TRUE, so a rename of the key is caught by the sweep: an absent
    // `isDefault` decodes as false (an older engine), which a false value
    // could not tell apart.
    isDefault: true,
    scenario: {
        name: "Series A with a hiring ramp",
        created: "2026-09-18",
        updated: "2026-09-20",
        lines: [
            {
                id: "rule:0:0",
                group: "rule:0",
                role: "flow",
                account: "expenses:rent",
                amount: {commodity: "$", quantity: {mantissa: "420000", places: 2}, precision: 2},
                period: {raw: "monthly", simple: "monthly", base: null, from: null, to: null},
                growth: {rate: {mantissa: "2", places: 2}, unit: "year"},
                opening: null,
                note: "projection",
                counter: null,
                gains: null,
                source: "journal",
                comment: "",
                ruleComment: "",
            },
        ],
        events: [
            {
                id: "rule:1",
                date: "2027-03-01",
                description: "Series A",
                postings: [
                    {account: "assets:cash", amount: {commodity: "$", quantity: {mantissa: "200000000", places: 2}, precision: 2}, comment: "the round"},
                ],
                counter: null,
                comment: "priced round",
            },
        ],
        cash: null,
        autoRules: [],
        accountTypes: {},
        declarations: "",
        // What no golden can carry — a disabled item, a piece of
        // file text — so the rename sweep reaches every one of their keys.
        layout: [
            {kind: "fixed", key: "fixed:0", origin: 0, disabled: false, attached: "", raw: "account expenses:rent  ; type: X\n"},
            {kind: "comment", key: "comment:0", origin: 1, disabled: false, attached: "", raw: ";;;;;;;;;;;;;;;;;;;;;;\n;; Costs\n"},
            {
                kind: "rule",
                key: "rule:0",
                origin: 2,
                disabled: false,
                attached: "; Rent, from the lease.\n",
                raw: "; Rent, from the lease.\n~ monthly  projection\n    (expenses:rent)  $4200.00  ; growth: 2%/yr\n",
            },
            {kind: "event", key: "rule:1", origin: null, disabled: true, attached: "", raw: ""},
        ],
        comments: [{key: "comment:0", style: "section", raw: ";;;;;;;;;;;;;;;;;;;;;;\n;; Costs\n", text: "Costs"}],
        fixed: [{key: "fixed:0", raw: "account expenses:rent  ; type: X\n"}],
    },
};

describe("UNIT nativeDecode — a scenario's auto rules", () => {
    const base = golden("projections-seed") as Record<string, unknown>;
    const form = {
        matchAccount: "revenue:sales",
        matchAnywhere: false,
        extraQuery: "",
        postings: [
            {account: "expenses:commission", kind: "percent", percent: {mantissa: "35", places: 1}, amount: null},
            {account: "expenses:fee", kind: "fixed", percent: null, amount: {commodity: "$", quantity: {mantissa: "25", places: 0}, precision: 0}},
        ],
        counter: "assets:checking",
        comment: "sales",
        forecastOnly: true,
    };
    const rule = {
        raw: "= ^revenue:sales(:|$) tag:_generated-transaction\n",
        query: "^revenue:sales(:|$) tag:_generated-transaction",
        unsupported: null,
        form,
        block: 3,
        key: "auto:3",
    };

    it("decodes a rule's form and block, and a locked rule's null form", () => {
        const scenario = decodeScenario({...base, autoRules: [rule, {...rule, form: null, block: null}]});
        expect(scenario.autoRules[0]).toEqual({
            ...rule,
            form: {
                ...form,
                postings: [
                    {account: "expenses:commission", kind: "percent", percent: {m: 35n, p: 1}, amount: null},
                    {account: "expenses:fee", kind: "fixed", percent: null, amount: {commodity: "$", quantity: {m: 25n, p: 0}, precision: 0}},
                ],
            },
        });
        expect(scenario.autoRules[1]).toMatchObject({form: null, block: null});
    });

    it("refuses a rule missing its form or block, or a posting carrying the other kind's number", () => {
        expect(() => decodeScenario({...base, autoRules: [without(rule, "form")]})).toThrow(ApiShapeError);
        expect(() => decodeScenario({...base, autoRules: [without(rule, "block")]})).toThrow(ApiShapeError);
        const crossed = {...form, postings: [{...form.postings[0], kind: "fixed"}]};
        expect(() => decodeScenario({...base, autoRules: [{...rule, form: crossed}]})).toThrow(ApiShapeError);
        expect(() => decodeScenario({...base, autoRules: [{...rule, form: {...form, postings: [{...form.postings[0], kind: "share"}]}}]})).toThrow(
            ApiShapeError
        );
    });

    it("round-trips the scenario file's own account types, so an edited rule is signed as it was served", () => {
        const scenario = decodeScenario({...base, accountTypes: {"hmrc:paye": "liability"}});
        expect(scenario.accountTypes).toEqual({"hmrc:paye": "liability"});
        expect(scenarioToWire(cloneScenario(scenario)).accountTypes).toEqual({"hmrc:paye": "liability"});
    });

    it("hands the scenario file's own declarations back exactly as served", () => {
        const declarations = "commodity 1.000,00 EUR\ndecimal-mark ,\naccount gigs  ; type: R\n";
        const scenario = decodeScenario({...base, declarations});
        expect(scenario.declarations).toBe(declarations);
        expect(scenarioToWire(cloneScenario(scenario)).declarations).toBe(declarations);
        expect(() => decodeScenario(without(base, "declarations"))).toThrow(ApiShapeError);
    });

    it("refuses absent account types, or a type it does not know", () => {
        expect(() => decodeScenario(without(base, "accountTypes"))).toThrow(ApiShapeError);
        expect(() => decodeScenario({...base, accountTypes: {"hmrc:paye": "debt"}})).toThrow(ApiShapeError);
        expect(() => decodeScenario({...base, accountTypes: ["hmrc:paye"]})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — a scenario amount's cost and lot", () => {
    const raw = golden("projections-seed") as {lines: Record<string, unknown>[]};
    const withAnnotation = (annotation: unknown) => ({
        ...raw,
        lines: raw.lines.map((line, i) => (i === 0 ? {...line, amount: {...(line.amount as Record<string, unknown>), annotation}} : line)),
    });

    it("keeps the annotation exactly as served, and leaves it out when the server sent none", () => {
        const scenario = decodeScenario(withAnnotation("{$250.00} @ $260.00"));
        expect(scenario.lines[0].amount.annotation).toBe("{$250.00} @ $260.00");
        expect(Object.isFrozen(scenario.lines[0].amount)).toBe(true);
        expect("annotation" in scenario.lines[1].amount).toBe(false);
    });

    it("an annotation that is not a string throws rather than being dropped", () => {
        expect(() => decodeScenario(withAnnotation(1.15))).toThrow(ApiShapeError);
        expect(() => decodeScenario(withAnnotation(null))).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — the projection seed over its golden", () => {
    const raw = golden("projections-seed");

    it("decodes the seeded scenario, keeping the JOURNAL's sign on every amount", () => {
        const scenario = decodeScenario(raw);
        // No name: naming it is the Save As dialog's job, and a placeholder here
        // would become a filename nobody chose.
        expect(scenario.name).toBe("");
        expect(scenario.created).toBeNull();
        expect(scenario.updated).toBeNull();
        expect(scenario.events).toEqual([]);

        const salary = scenario.lines.find((l) => l.account === "income:salary");
        expect(salary).toBeDefined();
        // Revenue is NEGATIVE on the wire, exactly as the posting is written.
        expect(salary?.amount.quantity).toEqual({m: -518833n, p: 2});
        expect(salary?.amount.precision).toBe(2);
        expect(salary?.source).toBe("unbudgeted");
        expect(salary?.growth).toBeNull();
        expect(salary?.period).toEqual({raw: "monthly", simple: "monthly", base: null, from: null, to: null});

        const housing = scenario.lines.find((l) => l.account === "expenses:housing");
        expect(housing?.amount.quantity).toEqual({m: 187500n, p: 2});
        // The flag that lets the table say a figure is estimated from history
        // rather than something the user wrote.
        expect(housing?.source).toBe("unbudgeted");
        expect(housing?.note).toContain("average over");
    });

    it("an ABSENT amount throws rather than defaulting to zero (DRY-3)", () => {
        const scenario = golden("projections-seed") as {lines: Record<string, unknown>[]};
        const dropAmountField = (field: string) => ({
            ...scenario,
            lines: scenario.lines.map((line, i) => (i === 0 ? {...line, amount: without(line.amount as Record<string, unknown>, field)} : line)),
        });
        expect(() => decodeScenario({...scenario, lines: [without(scenario.lines[0], "amount"), ...scenario.lines.slice(1)]})).toThrow(ApiShapeError);
        expect(() => decodeScenario(dropAmountField("quantity"))).toThrow(ApiShapeError);
        // `precision` is not `quantity.places`, and guessing it gets the growth
        // curve wrong — so it is demanded too.
        expect(() => decodeScenario(dropAmountField("precision"))).toThrow(ApiShapeError);
    });

    it("an absent NULLABLE field throws too: on this wire every option is sent as an explicit null", () => {
        const scenario = golden("projections-seed") as Record<string, unknown> & {lines: Record<string, unknown>[]};
        expect(() => decodeScenario(without(scenario, "created"))).toThrow(ApiShapeError);
        expect(() => decodeScenario(without(scenario, "updated"))).toThrow(ApiShapeError);
        expect(() => decodeScenario({...scenario, lines: [without(scenario.lines[0], "growth")]})).toThrow(ApiShapeError);
        expect(() =>
            decodeScenario({...scenario, lines: [{...scenario.lines[0], period: without(scenario.lines[0].period as Record<string, unknown>, "from")}]})
        ).toThrow(ApiShapeError);
    });

    it("an unknown source or growth unit throws rather than falling back", () => {
        const scenario = golden("projections-seed") as {lines: Record<string, unknown>[]};
        expect(() => decodeScenario({...scenario, lines: [{...scenario.lines[0], source: "guessed"}]})).toThrow(ApiShapeError);
        expect(() => decodeScenario({...scenario, lines: [{...scenario.lines[0], growth: {rate: dec(3, 2), unit: "fortnight"}}]})).toThrow(ApiShapeError);
    });

    it("decodes a growth rate as the FRACTION it is, never a percentage", () => {
        const scenario = golden("projections-seed") as {lines: Record<string, unknown>[]};
        const withGrowth = decodeScenario({...scenario, lines: [{...scenario.lines[0], growth: {rate: dec(3, 2), unit: "year"}}]});
        expect(withGrowth.lines[0].growth).toEqual({rate: {m: 3n, p: 2}, unit: "year"});
    });

    it("throws on a body that is not a scenario", () => {
        expect(() => decodeScenario(null)).toThrow(ApiShapeError);
        expect(() => decodeScenario({lines: []})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — the scenario file listing", () => {
    it("decodes both groups and keeps `writable` per file", () => {
        const index = decodeProjectionIndex(PROJECTION_INDEX);
        expect(index.rootLabel).toBe("ledger");
        expect(index.editable).toBe(true);
        expect(index.truncated).toBe(false);
        expect(index.directories).toEqual(["", "plans"]);
        expect(index.warnings).toHaveLength(1);

        const [projection, budget] = index.files;
        expect(projection.isProjection).toBe(true);
        expect(projection.name).toBe("Series A with a hiring ramp");
        expect(projection.writable).toBe(true);
        // A file the main journal includes is LISTED (so it can be loaded) and
        // flagged un-writable.
        expect(budget.isProjection).toBe(false);
        expect(budget.name).toBeNull();
        expect(budget.writable).toBe(false);
    });

    it("an ABSENT `writable` is a broken contract, never a permissive default", () => {
        // A decoder that read a missing key as `true` would offer Save over the
        // user's main journal and let the engine be the one to say no.
        const files = [{...PROJECTION_INDEX.files[0], writable: undefined}];
        expect(() => decodeProjectionIndex({...PROJECTION_INDEX, files})).toThrow(ApiShapeError);
    });

    it("a missing files array is a shape error rather than an empty list", () => {
        expect(() => decodeProjectionIndex({...PROJECTION_INDEX, files: undefined})).toThrow(ApiShapeError);
    });

    it("decodes the default marker per file", () => {
        const index = decodeProjectionIndex(PROJECTION_INDEX);
        expect(index.defaultSupported).toBe(true);
        expect(index.files.map((file) => file.isDefault)).toEqual([true, false]);
    });

    it("an engine that sends no `isDefault` predates the marker: unsupported, nothing marked", () => {
        const files = PROJECTION_INDEX.files.map((file) => ({...file, isDefault: undefined}));
        const index = decodeProjectionIndex({...PROJECTION_INDEX, files});
        expect(index.defaultSupported).toBe(false);
        expect(index.files.every((file) => !file.isDefault)).toBe(true);
    });

    it("an `isDefault` that is not a boolean, or present on only some files, is a broken contract", () => {
        const yes = [{...PROJECTION_INDEX.files[0], isDefault: "yes"}, PROJECTION_INDEX.files[1]];
        expect(() => decodeProjectionIndex({...PROJECTION_INDEX, files: yes})).toThrow(ApiShapeError);
        const half = [PROJECTION_INDEX.files[0], {...PROJECTION_INDEX.files[1], isDefault: undefined}];
        expect(() => decodeProjectionIndex({...PROJECTION_INDEX, files: half})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — setting the default scenario", () => {
    it("decodes every changed file with its before and after revisions", () => {
        expect(decodeDefaultChange(DEFAULT_CHANGE)).toEqual(DEFAULT_CHANGE);
        expect(decodeDefaultChange({changed: []})).toEqual({changed: []});
    });

    it("refuses a body without `changed`, or an entry missing a revision", () => {
        expect(() => decodeDefaultChange({})).toThrow(ApiShapeError);
        const [first] = DEFAULT_CHANGE.changed;
        expect(() => decodeDefaultChange({changed: [{...first, before: undefined}]})).toThrow(ApiShapeError);
        expect(() => decodeDefaultChange({changed: [{...first, isDefault: "true"}]})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — one scenario file", () => {
    it("decodes the revision, the writable flag and the scenario inside", () => {
        const file = decodeScenarioFile(SCENARIO_FILE);
        expect(file.id).toBe("plans/projection-series-a.journal");
        expect(file.label).toBe("series-a");
        expect(file.revision).toBe("812-9f2c1a");
        expect(file.writable).toBe(true);
        expect(file.scenario.name).toBe("Series A with a hiring ramp");
        expect(file.scenario.lines[0].growth).toEqual({rate: {m: 2n, p: 2}, unit: "year"});
        // A `~ DATE` block comes back as an EVENT, not a one-off line.
        expect(file.scenario.events[0].date).toBe("2027-03-01");
        // Comments, the layout (disabled flag and all), comment
        // pieces and file text, decoded as sent.
        expect(file.scenario.events[0].comment).toBe("priced round");
        expect(file.scenario.events[0].postings[0].comment).toBe("the round");
        expect(file.scenario.layout.map((item) => [item.kind, item.key, item.origin, item.disabled])).toEqual([
            ["fixed", "fixed:0", 0, false],
            ["comment", "comment:0", 1, false],
            ["rule", "rule:0", 2, false],
            ["event", "rule:1", null, true],
        ]);
        expect(file.scenario.layout[2].attached).toBe("; Rent, from the lease.\n");
        expect(file.scenario.layout[2].raw).toContain("~ monthly  projection\n");
        expect(file.scenario.comments).toEqual([{key: "comment:0", style: "section", raw: ";;;;;;;;;;;;;;;;;;;;;;\n;; Costs\n", text: "Costs"}]);
        expect(file.scenario.fixed).toEqual([{key: "fixed:0", raw: "account expenses:rent  ; type: X\n"}]);
    });

    it("refuses an unknown piece kind or comment style, and an absent layout, comments or fixed", () => {
        const scenario = SCENARIO_FILE.scenario;
        const withScenario = (patch: Record<string, unknown>) => ({...SCENARIO_FILE, scenario: {...scenario, ...patch}});
        expect(() => decodeScenarioFile(withScenario({layout: [{...scenario.layout[0], kind: "directive"}]}))).toThrow(ApiShapeError);
        expect(() => decodeScenarioFile(withScenario({comments: [{...scenario.comments[0], style: "banner"}]}))).toThrow(ApiShapeError);
        expect(() => decodeScenarioFile(withScenario({layout: [{...scenario.layout[0], origin: -1}]}))).toThrow(ApiShapeError);
        for (const field of ["layout", "comments", "fixed"]) {
            expect(() => decodeScenarioFile(withScenario({[field]: undefined}))).toThrow(ApiShapeError);
        }
    });

    it("an absent `isDefault` is an older engine's file, never the default", () => {
        expect(decodeScenarioFile(SCENARIO_FILE).isDefault).toBe(true);
        expect(decodeScenarioFile({...SCENARIO_FILE, isDefault: undefined}).isDefault).toBe(false);
        expect(() => decodeScenarioFile({...SCENARIO_FILE, isDefault: "yes"})).toThrow(ApiShapeError);
    });

    it("an ABSENT revision is a broken contract, never an empty string", () => {
        // `revision: ""` means CREATE on the way back, and a create is O_EXCL —
        // so defaulting it would turn the next Save of an open file into "a file
        // already exists there" about the file being edited.
        expect(() => decodeScenarioFile({...SCENARIO_FILE, revision: undefined})).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — one entry's text", () => {
    it("decodes `{text}`, and refuses a body without it", () => {
        expect(decodeRenderedEntry({text: "~ monthly  rent\n    expenses:rent  $1.00\n"})).toEqual({text: "~ monthly  rent\n    expenses:rent  $1.00\n"});
        expect(decodeRenderedEntry({text: ""})).toEqual({text: ""});
        expect(() => decodeRenderedEntry({})).toThrow(ApiShapeError);
        expect(() => decodeRenderedEntry({text: 3})).toThrow(ApiShapeError);
        expect(() => decodeRenderedEntry(null)).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — a projection run", () => {
    it("decodes the cutoff, the lookback, the cash series, the runway and the warnings", () => {
        const projection = decodeProjection(PROJECTION_RUN);
        expect(projection.buckets).toEqual(["2026-08", "2026-09"]);
        expect(projection.lookback).toEqual(["2026-07"]);
        expect(projection.actualsEnd).toBe("2026-08-01");
        expect(projection.projectedFrom).toBe(1);
        // The opening balance is a real figure from the journal, not values[-1] of an earlier window.
        expect(projection.cash.opening.get("$")).toEqual({m: 500000n, p: 2});
        expect(projection.cash.values).toHaveLength(2);
        expect(projection.runway).toEqual({bucket: 1, label: "Sep 2026", date: "2026-09-30", periods: 2});
        expect(projection.warnings).toHaveLength(1);
    });

    it("decodes the three statements through the Reports tab's own decoders", () => {
        const projection = decodeProjection(PROJECTION_RUN);
        expect(projection.incomeStatement).toEqual(decodeIncomeStatementReport(golden("incomestatement-grouped-monthly")));
        expect(projection.cashFlow).toEqual(decodeCashFlowStatement(golden("cashflow")));
        const sheet = projection.balanceSheet;
        expect(sheet.kind).toBe("balanceSheetColumns");
        expect(sheet.columns.map((column) => column.label)).toEqual(["Jul 2026", "Aug 2026", "Sep 2026"]);
        // A group with no balance in a column reads EMPTY there, not missing.
        const cash = sheet.sections[0].groups[0];
        expect(cash.total.map((figure) => figure.get("$") ?? null)).toEqual([{m: 500000n, p: 2}, {m: 80000n, p: 2}, null]);
        expect(cash.rows[0].amount).toHaveLength(3);
        expect([cash.rows[0].kind, cash.rows[0].label, cash.rows[0].level]).toEqual(["account", "Checking", 0]);
        expect(sheet.balanced).toEqual([true, true, false]);
        expect(sheet.meta?.unpriced).toEqual(["GLD"]);
    });

    it("decodes the compare block, and null when not asked, never absent", () => {
        const {compare} = decodeProjection(PROJECTION_RUN);
        expect(compare).not.toBeNull();
        expect(compare?.columns).toBe(2);
        expect(compare?.from).toBe("2026-08-01");
        expect(compare?.cash.projected).toHaveLength(2);
        expect(compare?.incomeStatement.buckets?.map((bucket) => bucket.key)).toEqual(["2026-06", "2026-07", "projected:2026-06", "projected:2026-07"]);
        expect(compare?.balanceSheet.columns.map((column) => column.key)).toEqual(["2026-08", "2026-09", "projected:2026-08", "projected:2026-09"]);
        expect(compare?.accounts?.buckets).toEqual(["2026-08", "2026-09", "projected:2026-08", "projected:2026-09"]);
        expect(compare?.warnings).toHaveLength(1);
        expect(decodeProjection({...PROJECTION_RUN, compare: null}).compare).toBeNull();
        expect(() => decodeProjection({...PROJECTION_RUN, compare: undefined})).toThrow(ApiShapeError);
    });

    it("a compare statement or cash series of the wrong width is refused", () => {
        const wrong = (patch: Record<string, unknown>) => () => decodeProjection({...PROJECTION_RUN, compare: {...COMPARE, ...patch}});
        expect(wrong({columns: 3})).toThrow(ApiShapeError);
        expect(wrong({columns: 0})).toThrow(ApiShapeError);
        expect(wrong({cash: {...COMPARE.cash, projected: COMPARE.cash.projected.slice(1)}})).toThrow(ApiShapeError);
        expect(wrong({cashFlow: PROJECTION_RUN.cashFlow})).toThrow(ApiShapeError);
        expect(wrong({balanceSheet: PROJECTION_RUN.balanceSheet})).toThrow(ApiShapeError);
        expect(wrong({accounts: PROJECTION_RUN.accounts})).toThrow(ApiShapeError);
    });

    it("decodes the accounts whose projected flow is far from their history", () => {
        const [mortgage] = decodeProjection(PROJECTION_RUN).unusual;
        expect(mortgage.account).toBe("liabilities:mortgage");
        expect(mortgage.kind).toBe("high");
        expect(toNumber(mortgage.projected)).toBe(18500);
        expect(toNumber(mortgage.usual)).toBe(1850);
        expect(mortgage.months).toBe(12);
        expect(mortgage.groups).toEqual(["rule:3"]);
        expect(decodeProjection({...PROJECTION_RUN, unusual: []}).unusual).toEqual([]);
        // Always sent: an absent key is a broken contract, not "nothing unusual".
        expect(() => decodeProjection({...PROJECTION_RUN, unusual: undefined})).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, unusual: [{...PROJECTION_RUN.unusual[0], kind: "odd"}]})).toThrow(ApiShapeError);
    });

    it("decodes two rules that each look like an account's usual amount", () => {
        const doubled = decodeProjection(PROJECTION_RUN).unusual[1];
        expect(doubled.kind).toBe("doubled");
        expect(doubled.groups).toEqual(["rule:4", "rule:5"]);
    });

    it("decodes every recurring line's rate", () => {
        const [salary, mortgage] = decodeProjection(PROJECTION_RUN).rates;
        expect([salary.group, salary.line, salary.firesPerYear, toNumber(salary.perMonth)]).toEqual(["rule:0", "salary", 26, 8666.67]);
        expect(mortgage.firesPerYear).toBe(12);
        expect(decodeProjection({...PROJECTION_RUN, rates: []}).rates).toEqual([]);
        // Always sent: an absent key is a broken contract, not "no rates".
        expect(() => decodeProjection({...PROJECTION_RUN, rates: undefined})).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, rates: [{group: "rule:0", line: "salary", firesPerYear: 26}]})).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, rates: [{...PROJECTION_RUN.rates[0], firesPerYear: -1}]})).toThrow(ApiShapeError);
    });

    it("decodes the inferred defaults the table greys out", () => {
        const {defaults} = decodeProjection(PROJECTION_RUN);
        expect(defaults.cash).toBe("assets:bank:checking");
        expect(defaults.gains).toBe("equity:unrealized gains");
        expect(defaults.lines.get("rule:0")).toBe("assets:bank:checking");
        expect(defaults.events.get("legal")).toBe("assets:bank:savings");
    });

    it("a column array of the wrong length is refused, never shifted under the wrong date", () => {
        const sheet = PROJECTION_RUN.balanceSheet;
        expect(() => decodeProjection({...PROJECTION_RUN, balanceSheet: {...sheet, netWorth: sheet.netWorth.slice(1)}})).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, balanceSheet: {...sheet, balanced: [true]}})).toThrow(ApiShapeError);
    });

    it("a divider past the last statement column is refused", () => {
        expect(() => decodeProjection({...PROJECTION_RUN, projectedFrom: 4})).toThrow(ApiShapeError);
    });

    it("a null runway is a real answer — the cash never crosses zero", () => {
        expect(decodeProjection({...PROJECTION_RUN, runway: null}).runway).toBeNull();
    });

    it("an ABSENT runway is a broken contract, not a null", () => {
        expect(() => decodeProjection(without(PROJECTION_RUN, "runway"))).toThrow(ApiShapeError);
    });

    it("decodes the per-row asset attribution, keeping BOTH balances", () => {
        const [brokerage, house] = decodeProjection(PROJECTION_RUN).assets;
        expect(brokerage.group).toBe("rule:1");
        expect(brokerage.account).toBe("assets:brokerage");
        expect(brokerage.journalOpening.get("$")).toEqual({m: 51230000n, p: 2});
        expect(brokerage.growth.get("$")).toEqual({m: 3586100n, p: 2});
        // The overridden row keeps the LEDGER's figure beside the user's. A
        // decoder that defaulted `journalOpening` to `opening` would show the
        // override as the ledger's own number, which is the exact failure the
        // Balance column exists to prevent.
        expect(house.journalOpening.get("$")).toEqual({m: 51230000n, p: 2});
        expect(house.opening.get("$")).toEqual({m: 64000000n, p: 2});
    });

    it("an ABSENT assets array is a broken contract, not an empty one", () => {
        // `[]` is a real answer — this scenario holds no asset rows. A missing
        // key is an engine whose field was renamed, and a `?? []` would blank
        // every Balance column rather than say so.
        expect(() => decodeProjection(without(PROJECTION_RUN, "assets"))).toThrow(ApiShapeError);
        expect(decodeProjection({...PROJECTION_RUN, assets: []}).assets).toEqual([]);
    });

    it("decodes the Accounts reading: sections, each saying how it reads", () => {
        const accounts = decodeProjection(PROJECTION_RUN).accounts;
        expect(accounts?.periods.map((period) => period.label)).toEqual(["Jul 2026", "Aug 2026", "Sep 2026"]);
        expect([accounts?.sections[0]?.section, accounts?.sections[0]?.reading]).toEqual(["expenses", "change"]);
        expect(accounts?.sections[0]?.rows[0]?.summary.get("$")).toEqual({m: 840000n, p: 2});
    });

    it("refuses an Accounts section it does not know, a reading it does not know, or a short column array", () => {
        const section = PROJECTION_RUN.accounts.sections[0]!;
        const withSection = (patch: Record<string, unknown>) => ({
            ...PROJECTION_RUN,
            accounts: {...PROJECTION_RUN.accounts, sections: [{...section, ...patch}]},
        });
        expect(() => decodeProjection(withSection({section: "income"}))).toThrow(ApiShapeError);
        expect(() => decodeProjection(withSection({reading: "historical"}))).toThrow(ApiShapeError);
        expect(() => decodeProjection(withSection({totals: [{}, {}]}))).toThrow(ApiShapeError);
    });

    it("decodes the generated transactions as journal rows, each with its origin", () => {
        const journal = decodeProjection(PROJECTION_RUN).journal;
        expect(journal?.total).toBe(1);
        expect(journal?.truncated).toBe(false);
        expect(journal?.entries[0]?.origin).toEqual({kind: "rule", key: "rule:0"});
        const txn = journal?.entries[0]?.txn;
        expect(txn?.date).toBe("2026-08-01");
        expect(txn?.tags).toContainEqual(["generated-transaction", "~ monthly"]);
        expect(txn?.postings[0]?.amounts[0]?.qty).toEqual({m: 420000n, p: 2});
    });

    it("null Accounts and Journal readings are real answers; ABSENT ones are broken contracts", () => {
        const none = decodeProjection({...PROJECTION_RUN, accounts: null, journal: null});
        expect(none.accounts).toBeNull();
        expect(none.journal).toBeNull();
        expect(() => decodeProjection(without(PROJECTION_RUN, "accounts"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "journal"))).toThrow(ApiShapeError);
    });

    it("carries each entry's search text, and refuses an entry without one", () => {
        expect(decodeProjection(PROJECTION_RUN).journal?.entries[0]?.haystack).toContain("expenses:rent");
        const entry = PROJECTION_RUN.journal.entries[0]!;
        const bare = {...PROJECTION_RUN, journal: {...PROJECTION_RUN.journal, entries: [without(entry, "haystack")]}};
        expect(() => decodeProjection(bare)).toThrow(ApiShapeError);
    });

    it("refuses an origin of an unknown kind, and more entries than the total", () => {
        const entry = PROJECTION_RUN.journal.entries[0]!;
        const odd = {...PROJECTION_RUN, journal: {...PROJECTION_RUN.journal, entries: [{...entry, origin: {kind: "budget", key: "x"}}]}};
        expect(() => decodeProjection(odd)).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, journal: {...PROJECTION_RUN.journal, total: 0}})).toThrow(ApiShapeError);
    });

    it("an absent series or opening balance throws rather than charting zeros", () => {
        expect(() => decodeProjection(without(PROJECTION_RUN, "cash"))).toThrow(ApiShapeError);
        expect(() => decodeProjection({...PROJECTION_RUN, cash: without(PROJECTION_RUN.cash, "opening")})).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "balanceSheet"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "incomeStatement"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "lookback"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "actualsEnd"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "defaults"))).toThrow(ApiShapeError);
        expect(() => decodeProjection(without(PROJECTION_RUN, "warnings"))).toThrow(ApiShapeError);
    });

    it("throws on a body that is not a projection", () => {
        expect(() => decodeProjection(null)).toThrow(ApiShapeError);
        expect(() => decodeProjection("nope")).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — a prices update", () => {
    const updated = (extra: Record<string, unknown> = {}) => ({
        files: [{journalId: "prices.journal", label: "prices.journal", writable: true, priceCount: 4}],
        results: [
            {
                symbol: "SAP",
                yahooTicker: "SAP.DE",
                outcome: "updated",
                journalId: "prices.journal",
                date: "2026-06-30",
                price: {mantissa: "18000", places: 2},
                ...extra,
            },
        ],
    });

    it("reads the commodity a price was written in, when it is not the base", () => {
        expect(decodePricesUpdateResponse(updated({commodity: "€"})).results[0]!.commodity).toBe("€");
    });

    it("reads an absent commodity as the base", () => {
        expect(decodePricesUpdateResponse(updated()).results[0]!.commodity).toBeNull();
    });

    it("refuses a commodity that is not a string", () => {
        expect(() => decodePricesUpdateResponse(updated({commodity: 3}))).toThrow(ApiShapeError);
    });

    it("reads an exchange rate apart from a security's price, absent as a price", () => {
        expect(decodePricesUpdateResponse(updated({symbol: "€", yahooTicker: "EURUSD=X", commodity: "$", rate: true})).results[0]).toMatchObject({
            symbol: "€",
            commodity: "$",
            rate: true,
        });
        expect(decodePricesUpdateResponse(updated()).results[0]!.rate).toBe(false);
    });
});

describe("UNIT nativeDecode — the prices status's exchange rates", () => {
    // The shape `prices_api.rs` answers for a ₹ book that also holds $ and €
    // (fixtures/conversions/multi-currency.journal); one currency can't be
    // fetched, so it has a note and no pair.
    const status = (extra: Record<string, unknown> = {}) => ({
        editable: true,
        quoteCommodity: "$",
        symbols: [],
        routes: [],
        files: [],
        ratesIn: "₹",
        rates: [
            {
                commodity: "$",
                code: "USD",
                ticked: true,
                from: "$",
                to: "₹",
                yahooTicker: "USDINR=X",
                lastHeld: "2026-12-20",
                due: true,
                journalId: "prices/USD.prices",
                create: true,
                note: null,
            },
            {
                commodity: "¥",
                code: null,
                ticked: false,
                from: null,
                to: null,
                yahooTicker: null,
                lastHeld: null,
                due: false,
                journalId: null,
                create: false,
                note: "¥ has no currency code Ledgeline knows.",
            },
        ],
        ...extra,
    });

    it("reads each currency with its pair, ticker, file and note", () => {
        const decoded = decodePricesStatus(status());
        expect(decoded.ratesIn).toBe("₹");
        expect(decoded.rates).toEqual([
            {
                commodity: "$",
                code: "USD",
                ticked: true,
                from: "$",
                to: "₹",
                yahooTicker: "USDINR=X",
                lastHeld: "2026-12-20",
                due: true,
                journalId: "prices/USD.prices",
                create: true,
                note: null,
            },
            {
                commodity: "¥",
                code: null,
                ticked: false,
                from: null,
                to: null,
                yahooTicker: null,
                lastHeld: null,
                due: false,
                journalId: null,
                create: false,
                note: "¥ has no currency code Ledgeline knows.",
            },
        ]);
    });

    it("reads an engine older than exchange rates as offering none", () => {
        const older: Record<string, unknown> = status();
        delete older.ratesIn;
        delete older.rates;
        expect(decodePricesStatus(older)).toMatchObject({ratesIn: null, rates: []});
    });

    it("refuses rates it cannot read", () => {
        expect(() => decodePricesStatus(status({rates: "€"}))).toThrow(ApiShapeError);
        expect(() => decodePricesStatus(status({rates: [{commodity: 3}]}))).toThrow(ApiShapeError);
        expect(() => decodePricesStatus(status({rates: [{commodity: "€", yahooTicker: 5}]}))).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — the Commodities block and the prices taken from costs", () => {
    // Literals in the shape of fixtures/conversions/multi-currency.journal:
    // the engine goldens (sample.journal) carry the block once the engine
    // writes it, but not the cost-inferred prices this needs.
    const BLOCK = {present: ["₹", "$", "€", "POINTS", "TOK", "AAPL", "SAP", "VTI"], showIn: ["₹", "$", "€"], hasCosts: true};
    const FROM_COSTS = [
        {commodity: "VTI", target: "$", date: "2026-05-01", price: dec(25000, 2)},
        {commodity: "TOK", target: "$", date: "2026-04-10", price: dec(25, 7)},
    ];
    const ACCOUNTS = {buckets: ["2026-06"], periods: periodsOf(["2026-06"]), sections: []};

    it("decodes the block beside meta on every report that offers the control", () => {
        const reports = [
            decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), commodities: BLOCK}),
            decodeBalanceSheetColumns({...(golden("balancesheet-columns") as object), commodities: BLOCK}),
            decodeIncomeStatementReport({...(GROUPED_INCOME_STATEMENT as object), commodities: BLOCK}),
            decodeFlowReport({...(FLOW_REPORT as object), commodities: BLOCK}),
            decodeAccountReport({...ACCOUNTS, commodities: BLOCK}),
        ];
        for (const report of reports) {
            expect(report.commodities).toEqual(BLOCK);
            expect(Object.isFrozen(report.commodities)).toBe(true);
            expect(Object.isFrozen(report.commodities?.present)).toBe(true);
        }
    });

    it("reads no block as no control: Projections and an older engine send none", () => {
        expect(decodeBalanceSheetReport(GROUPED_BALANCE_SHEET).commodities).toBeUndefined();
        expect(decodeIncomeStatementReport(GROUPED_INCOME_STATEMENT).commodities).toBeUndefined();
        expect(decodeAccountReport(ACCOUNTS).commodities).toBeUndefined();
        expect(decodeAccountReport({...ACCOUNTS, commodities: null}).commodities).toBeUndefined();
    });

    it("demands every member of a block that is sent", () => {
        for (const key of ["present", "showIn", "hasCosts"] as const) {
            const partial = without(BLOCK, key);
            expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), commodities: partial}), key).toThrow(ApiShapeError);
        }
        expect(() => decodeIncomeStatementReport({...(GROUPED_INCOME_STATEMENT as object), commodities: {...BLOCK, present: [1]}})).toThrow(/present/);
    });

    it("refuses Accounts' old per-commodity list rather than reading it as no block", () => {
        const old = [{commodity: "AAPL", valueTargets: ["$"]}];
        expect(() => decodeAccountReport({...ACCOUNTS, commodities: old})).toThrow(ApiShapeError);
    });

    it("decodes meta.fromCosts, each price exact", () => {
        const report = decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), meta: {unpriced: ["POINTS"], fromCosts: FROM_COSTS}});
        expect(report.meta?.unpriced).toEqual(["POINTS"]);
        expect(report.meta?.fromCosts).toEqual([
            {commodity: "VTI", target: "$", date: "2026-05-01", price: {m: 25000n, p: 2}},
            {commodity: "TOK", target: "$", date: "2026-04-10", price: {m: 25n, p: 7}},
        ]);
        expect(Object.isFrozen(report.meta?.fromCosts)).toBe(true);
    });

    it("reads an absent fromCosts as none, on every report's meta", () => {
        expect(decodeBalanceSheetReport(GROUPED_BALANCE_SHEET).meta?.fromCosts).toEqual([]);
        const flows = decodeFlowReport({...(FLOW_REPORT as object), meta: {unpriced: ["BTC"]}});
        expect(flows.meta).toEqual({unpriced: ["BTC"], fromCosts: []});
        const accounts = decodeAccountReport({...ACCOUNTS, meta: {unpriced: [], fromCosts: FROM_COSTS.slice(0, 1)}});
        expect(accounts.meta?.fromCosts.map((price) => price.commodity)).toEqual(["VTI"]);
    });

    it("refuses a price from a cost that does not say what, in what, when and how much", () => {
        const meta = (entry: Record<string, unknown>) => ({...(GROUPED_BALANCE_SHEET as object), meta: {unpriced: [], fromCosts: [entry]}});
        const whole = FROM_COSTS[0];
        for (const key of ["commodity", "target", "date", "price"] as const) {
            expect(() => decodeBalanceSheetReport(meta(without(whole, key))), key).toThrow(ApiShapeError);
        }
        expect(() => decodeBalanceSheetReport(meta({...whole, date: "May 1"}))).toThrow(/YYYY-MM-DD/);
        expect(() => decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), meta: {unpriced: [], fromCosts: {}}})).toThrow(/fromCosts/);
    });
});

describe("UNIT nativeDecode — renaming any wire key is detected, not absorbed", () => {
    // `[name, decoder, body]`. The body is `golden(name)` for everything the
    // `fixtures/native/v1` manifest can replay, which is almost all of it.
    // `projections-run` is the exception and says why at its own entry.
    const DECODERS: [string, (raw: unknown) => unknown, unknown][] = [
        ["balancesheet", decodeSectionedReport, golden("balancesheet")],
        ["balancesheet-grouped", decodeBalanceSheetReport, golden("balancesheet-grouped")],
        ["balancesheet-columns", decodeBalanceSheetColumns, golden("balancesheet-columns")],
        ["incomestatement", decodeSectionedReport, golden("incomestatement")],
        ["incomestatement-grouped", decodeIncomeStatementReport, golden("incomestatement-grouped")],
        ["incomestatement-flows", decodeFlowReport, golden("incomestatement-flows")],
        ["incomestatement-grouped-monthly", decodeIncomeStatementReport, golden("incomestatement-grouped-monthly")],
        ["cashflow", decodeCashFlowStatement, golden("cashflow")],
        ["cashflow-range", decodeCashFlowStatement, golden("cashflow-range")],
        ["cashflow-total", decodeCashFlowStatement, golden("cashflow-total")],
        ["networth", decodePeriodReport, golden("networth")],
        ["budget", decodeBudgetReport, golden("budget")],
        ["budget-gaps", decodeBudgetGaps, golden("budget-gaps")],
        ["projections-seed", decodeScenario, golden("projections-seed")],
        // `POST /api/projections/run` cannot join `fixtures/native/v1`: that
        // manifest replays URIs and a run carries its scenario in a request
        // BODY, so `native_wire_golden.rs` asserts the directory and the
        // manifest agree exactly. The route is pinned
        // against the engine by `tests/projection_endpoints.rs`; this literal is
        // what makes its KEYS load-bearing on the TypeScript side, which is the
        // half that test cannot reach. It mirrors `WireProjection` field for
        // field, with a runway and a warning present so the sweep reaches every
        // one of them.
        ["projections-run", decodeProjection, PROJECTION_RUN],
        // Neither of these can be a golden, for the reason PROJECTION_INDEX's own
        // comment gives: they describe a directory tree, and `native_wire_golden.rs`
        // replays `fixtures/native/v1` from a URI manifest against one fixture
        // journal. Nothing here is in `TOLERATED` — every key of both bodies is
        // load-bearing, and both decoders use required-not-absent guards.
        ["projections-index", decodeProjectionIndex, PROJECTION_INDEX],
        ["projections-file", decodeScenarioFile, SCENARIO_FILE],
        ["projections-default", decodeDefaultChange, DEFAULT_CHANGE],
        // The ASSET-ROW wire, and a real golden rather than a
        // literal: `GET /api/projections/{id}` reads ONE file by id, which IS
        // replayable from a URI manifest — only the directory LISTING is not.
        // It carries what `projections-seed` structurally cannot, because
        // `fixtures/sample.journal` deliberately has no `~` rules: `role:
        // "asset"`, a non-null `opening`, a `line:`-derived id, and a growing
        // FLOW beside the asset rows.
        ["projections-asset", decodeScenarioFile, golden("projections-asset")],
        ["insights", decodeInsightsReport, golden("insights")],
        ["subscriptions", decodeSubscriptionsReport, golden("subscriptions")],
        ["holdings", decodeHoldingsReport, golden("holdings")],
        ["holdings-series", decodeHoldingsSeries, golden("holdings-series")],
        ["holdings-other", decodeOtherHoldingsReport, golden("holdings-other")],
        // Same decoder as the stock series, because the engine reuses
        // `WireHoldingsSeries` for it byte for byte. Swept separately anyway: the
        // two goldens have different VALUES, and a rename this one absorbs is not
        // necessarily one the other absorbs.
        ["holdings-other-series", decodeHoldingsSeries, golden("holdings-other-series")],
    ];

    // Renames these decoders CANNOT currently notice. Every one is a gap in the
    // FIXTURE, not in the decoder: the field's value in fixtures/sample.journal
    // happens to equal the value the decoder falls back to, so dropping the key
    // is indistinguishable from keeping it. Closing them needs journal data
    // sample.journal does not have (a `subscription:true` tag, a losing
    // position, an overall budget verdict that carries an amount).
    //
    // This list must only ever SHRINK. A new entry means a newly-added field can
    // be renamed in Rust and silently absorbed here — the DRY-3 bug, returning.
    // (The sample's budget closed both `goal` entries and its Prime membership
    // narrowed `$.annual` to `$.annual[].manual`; the one entry it added is a
    // path the golden never had before, because the budget summary was empty.)
    const TOLERATED = new Set([
        "subscriptions $.monthly[].manual", // no `subscription:true` tag in sample.journal
        "subscriptions $.annual[].manual", // ditto, on the one annual row (Prime)
        "holdings $.topLosers", // nothing is down as of 2026-07-08 → [] either way
        // An ABSENT `isDefault` must decode as false, because an
        // engine from before the marker sends none — so on a golden whose file
        // is not the default, dropping the key is indistinguishable from
        // keeping it. Not a gap in the DECODER's coverage: the inline
        // `projections-file` body runs the same decoder with `isDefault: true`,
        // and its rename is caught. Closing it here would need the golden's
        // fixture to be a marked `projection-*.journal`, which would put a
        // second heading in the e2e picker (see that fixture's own comment).
        "projections-asset $.isDefault",
        // An ABSENT `meta.fromCosts` must decode as none: the reports that
        // could send no key once, and `decodeReportMeta` is shared by all
        // of them. sample.journal's statements, budget, subscriptions,
        // as-recorded sheet and as-recorded cash flow value nothing through
        // a cost, so
        // the list is `[]` on both sides of a rename. The balance-sheet
        // columns golden, shown in $, and the net-worth golden, always
        // valued, do use cost-implied prices, so a rename IS caught there,
        // by the same decoder. The projection run reuses the cash-flow
        // golden, so it inherits that golden's gap.
        "balancesheet-grouped $.meta.fromCosts",
        "cashflow $.meta.fromCosts",
        "cashflow-range $.meta.fromCosts",
        "cashflow-total $.meta.fromCosts",
        "projections-run $.cashFlow.meta.fromCosts",
        "projections-run $.compare.cashFlow.meta.fromCosts",
        "budget $.meta.fromCosts",
        "budget-gaps $.meta.fromCosts",
        "subscriptions $.meta.fromCosts",
        "incomestatement-flows $.meta.fromCosts",
        "incomestatement-grouped $.meta.fromCosts",
        "incomestatement-grouped-monthly $.meta.fromCosts",
        "projections-run $.compare.incomeStatement.meta.fromCosts",
        "projections-run $.incomeStatement.meta.fromCosts",
        // `incomestatement-grouped $.meta.unpriced` used to sit here: no income
        // or expense account in sample.journal holds an unpriced commodity at
        // ANY range, so the list is `[]` on both sides of that rename. It is
        // closed now, and by the decoder rather than by the fixture:
        // `decodeReportMeta` DEMANDS `unpriced` inside a meta block that is
        // present, because all four `WireReportMeta` sites are one plain
        // `Vec<String>` that serde always writes.
    ]);

    /** Rename every key of every golden in turn; report the ones nothing noticed. */
    function sweep(): {tolerated: string[]; checked: number} {
        const tolerated: string[] = [];
        let checked = 0;
        for (const [name, decode, raw] of DECODERS) {
            const baseline = shape(decode(raw));
            const paths = new Set<string>();
            keyPaths(raw, "$", paths);

            for (const path of paths) {
                checked += 1;
                let absorbed: boolean;
                try {
                    absorbed = shape(decode(renameKeyAt(raw, "$", path))) === baseline;
                } catch {
                    absorbed = false; // threw — the rename was caught, which is the point
                }
                if (absorbed) tolerated.push(`${name} ${path}`);
            }
        }
        return {tolerated, checked};
    }

    it("every key in every golden is load-bearing, except the documented fixture gaps", () => {
        expect(new Set(sweep().tolerated)).toEqual(TOLERATED);
    });

    it("checks a meaningful number of keys (the sweep is actually running)", () => {
        expect(sweep().checked).toBeGreaterThan(300);
    });
});

describe("UNIT nativeDecode — the budget editor's listing", () => {
    /** One file, one monthly rule, two goals: an expense and an income one. */
    const LISTING = {
        editable: true,
        defaultTarget: "budget.journal",
        canCreateFile: false,
        createFileName: "budget.journal",
        files: [
            {
                journalId: "budget.journal",
                label: "budget.journal",
                revision: "abc123",
                writable: true,
                rules: [
                    {
                        block: 0,
                        line: 3,
                        period: {raw: "monthly", simple: "monthly"},
                        description: "household budget",
                        lines: [
                            {
                                index: 0,
                                line: 4,
                                account: "expenses:food",
                                unbalanced: true,
                                amount: {$: {mantissa: "40000", places: 2}},
                                entry: {commodity: "$", value: {mantissa: "40000", places: 2}},
                                inverted: false,
                            },
                            {
                                index: 1,
                                line: 5,
                                account: "income:interest",
                                unbalanced: true,
                                amount: {$: {mantissa: "-120000", places: 2}},
                                entry: {commodity: "$", value: {mantissa: "120000", places: 2}},
                                inverted: true,
                            },
                        ],
                    },
                ],
            },
        ],
    };

    it("carries the file's amount and the user's magnitude as two separate facts", () => {
        // This is the whole sign contract. `amount` is what hledger reads;
        // `entry` is what goes in the number box. Collapsing them — or deriving
        // one from the other in the browser — is how an income budget comes to
        // be written with the wrong sign, silently, and only for some accounts.
        const listing = decodeBudgetListing(LISTING);
        const [food, interest] = listing.files[0].rules[0].goals;

        expect(food.inverted).toBe(false);
        expect(food.amount?.get("$")).toEqual({m: 40000n, p: 2});
        expect(food.entry).toEqual({commodity: "$", value: {m: 40000n, p: 2}});

        expect(interest.inverted).toBe(true);
        expect(interest.amount?.get("$")).toEqual({m: -120000n, p: 2});
        expect(interest.entry).toEqual({commodity: "$", value: {m: 120000n, p: 2}});
    });

    it("reads the wire's `lines` as the domain's `goals`, keeping rule and file identity", () => {
        const listing = decodeBudgetListing(LISTING);
        expect(listing.editable).toBe(true);
        expect(listing.defaultTarget).toBe("budget.journal");
        expect(listing.files[0].revision).toBe("abc123");
        const rule = listing.files[0].rules[0];
        expect(rule.period).toEqual({raw: "monthly", simple: "monthly"});
        expect(rule.description).toBe("household budget");
        expect(rule.locked).toBeNull();
        expect(rule.goals.map((goal) => goal.account)).toEqual(["expenses:food", "income:interest"]);
    });

    // The two halves of a period are decoded on different terms, and the
    // asymmetry is the contract: every rule has words in its header, so an
    // absent `raw` is a malformed body; `simple` is absent for every rule the
    // editor cannot offer, which is an ordinary state.
    it("decodes a period the editor cannot offer as a raw string with a null `simple`", () => {
        const withRaw = (period: unknown) => ({
            ...LISTING,
            files: [{...LISTING.files[0], rules: [{...LISTING.files[0].rules[0], period}]}],
        });

        const locked = decodeBudgetListing(withRaw({raw: "every 2 weeks"}));
        expect(locked.files[0].rules[0].period).toEqual({raw: "every 2 weeks", simple: null});

        // An explicit null, and a `simple` this client does not know, both mean
        // "not offerable" rather than "refuse the whole listing".
        expect(decodeBudgetListing(withRaw({raw: "every 2 weeks", simple: null})).files[0].rules[0].period.simple).toBeNull();
        expect(decodeBudgetListing(withRaw({raw: "hourly", simple: "hourly"})).files[0].rules[0].period.simple).toBeNull();

        // An absent `raw`, or no period object at all, is a malformed body.
        expect(() => decodeBudgetListing(withRaw({simple: "monthly"}))).toThrow(ApiShapeError);
        expect(() => decodeBudgetListing(withRaw(undefined))).toThrow(ApiShapeError);
    });

    it("keeps a lock's sentence, which is the only thing that makes a read-only row actionable", () => {
        const locked = {
            ...LISTING,
            files: [
                {
                    ...LISTING.files[0],
                    rules: [
                        {
                            ...LISTING.files[0].rules[0],
                            locked: "its period is not one of daily, weekly, monthly, quarterly or yearly",
                            lines: [{...LISTING.files[0].rules[0].lines[0], locked: "it has no written amount", amount: undefined, entry: undefined}],
                        },
                    ],
                },
            ],
        };
        const listing = decodeBudgetListing(locked);
        expect(listing.files[0].rules[0].locked).toContain("not one of daily");
        const goal = listing.files[0].rules[0].goals[0];
        expect(goal.locked).toContain("no written amount");
        // Absent together: a line with no written amount has no box to type in.
        expect(goal.amount).toBeNull();
        expect(goal.entry).toBeNull();
    });

    it("refuses a body that is not a listing at all", () => {
        expect(() => decodeBudgetListing({editable: true})).toThrow(ApiShapeError);
        expect(() => decodeBudgetListing(null)).toThrow(ApiShapeError);
    });
});

describe("UNIT nativeDecode — the budget editor's reference strip", () => {
    const REFERENCE = {
        account: "expenses:food",
        interval: "monthly",
        inverted: false,
        periods: [
            {key: "2026-06", label: "Jun 2026", start: "2026-06-01", end: "2026-06-30", complete: true, total: {$: {mantissa: "61200", places: 2}}},
            {key: "2026-07", label: "Jul 2026", start: "2026-07-01", end: "2026-07-15", complete: false, total: {$: {mantissa: "38900", places: 2}}},
        ],
        average: {$: {mantissa: "61200", places: 2}},
        averagedPeriods: 1,
    };

    it("keeps the running period's flag and its clamped end", () => {
        const reference = decodeAccountReference(REFERENCE);
        expect(reference.periods.map((p) => p.complete)).toEqual([true, false]);
        expect(reference.periods[1].end).toBe("2026-07-15");
        expect(reference.periods[0].total.get("$")).toEqual({m: 61200n, p: 2});
    });

    it("reads an absent `complete` as finished, not as still running", () => {
        // The quiet reading: an engine that does not say must not put a "so far"
        // caveat on what is actually a whole month.
        const reference = decodeAccountReference({...REFERENCE, periods: [{...REFERENCE.periods[0], complete: undefined}]});
        expect(reference.periods[0].complete).toBe(true);
    });

    it("carries the average and how many periods it covers", () => {
        const reference = decodeAccountReference(REFERENCE);
        // The mean of the COMPLETE periods only — June, not June-and-part-of-July.
        expect(reference.average.get("$")).toEqual({m: 61200n, p: 2});
        expect(reference.averagedPeriods).toBe(1);
    });

    it("reads a missing average as ABSENT, never as zero", () => {
        // `averagedPeriods: 0` is "no complete period yet", which is a different
        // fact from an average of nil — the strip prints a number for one and
        // nothing for the other.
        const none = decodeAccountReference({...REFERENCE, average: undefined, averagedPeriods: undefined});
        expect(none.averagedPeriods).toBe(0);
        expect(none.average.size).toBe(0);
        // And an empty average WITH a count is a real answer: "you spent nothing,
        // twice". The two fields are decoded independently so that survives.
        const nothing = decodeAccountReference({...REFERENCE, average: {}, averagedPeriods: 2});
        expect(nothing.averagedPeriods).toBe(2);
        expect(nothing.average.size).toBe(0);
    });

    it("refuses a body with no periods array", () => {
        expect(() => decodeAccountReference({account: "a", interval: "monthly"})).toThrow(ApiShapeError);
    });
});

// The Budget column. `netIncomeBudget` is the switch, the way
// `prior` and `buckets` are: present (a figure or null) exactly with
// `budget=1`, and then every figure's `budget` key must be there too.
describe("UNIT nativeDecode — IncomeStatementReport Budget column", () => {
    type Raw = {sections: {groups: {rows: Record<string, unknown>[]}[]; budgetUnplaced?: unknown}[]} & Record<string, unknown>;
    const raw = (): Raw => structuredClone(BUDGETED_INCOME_STATEMENT) as Raw;

    it("leaves every budget null and the switch off without the column", () => {
        const plain = decodeIncomeStatementReport(OUTLINED_INCOME_STATEMENT);
        expect(plain.budgeted).toBe(false);
        expect(plain.netIncomeBudget).toBeNull();
        const opex = plain.sections[1];
        expect(opex.budget).toBeNull();
        expect(opex.budgetUnplaced).toEqual([]);
        expect(opex.groups.every((g) => g.budget === null && g.rows.every((r) => r.budget === null))).toBe(true);
    });

    it("decodes the goals, the `total` row and the footnote list", () => {
        const report = decodeIncomeStatementReport(BUDGETED_INCOME_STATEMENT);
        expect(report.budgeted).toBe(true);
        expect(report.netIncomeBudget?.get("$")).toEqual({m: -100000n, p: 2});
        const opex = report.sections[1];
        expect(opex.budget?.get("$")).toEqual({m: 100000n, p: 2});
        expect(opex.budgetUnplaced).toEqual([{account: "expenses:people", label: "People"}]);
        expect(report.sections[0].budget).toBeNull();
        const travel = opex.groups.find((g) => g.name === "Travel");
        expect(travel?.budget?.get("$")).toEqual({m: 80000n, p: 2});
        expect(travel?.rows.map((r) => [r.kind, r.label, r.budget?.get("$")?.m ?? null])).toEqual([
            ["account", "Flights", 50000n],
            ["heading", "Lodging", 30000n],
            ["other", "Lodging (other)", null],
            ["account", "Hotels", null],
            ["total", "Total Lodging", 30000n],
        ]);
    });

    it("throws when the column is on but a figure has no budget key", () => {
        const body = raw();
        delete body.sections[1].groups[0].rows[0].budget;
        expect(() => decodeIncomeStatementReport(body)).toThrow(/budget: missing/);
    });

    it("throws when the column is on but a section has no footnote list", () => {
        const body = raw();
        delete body.sections[0].budgetUnplaced;
        expect(() => decodeIncomeStatementReport(body)).toThrow(/budgetUnplaced: expected an array/);
    });

    it("throws on a budget figure sent without the column", () => {
        const body = raw();
        delete body.netIncomeBudget;
        expect(() => decodeIncomeStatementReport(body)).toThrow(/no Budget column/);
    });
});
