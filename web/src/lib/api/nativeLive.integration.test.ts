// INTEGRATION check against a live ledgeline-server. Skipped unless
// LEDGELINE_API_URL is set, e.g.:
//   target/debug/ledgeline-server fixtures/sample.journal --port 5000
//   LEDGELINE_API_URL=http://127.0.0.1:5000 vitest run nativeLive
//
// Drives the SAME fetch → decode → format pipeline the /reports and /holdings
// pages use (LedgelineApi + nativeDecode + the engine's reportStyles and the display helpers /
// formatTotals/styleOf/formatAmount), asserting the golden display strings —
// so a green run here is proof the pages render the correct numbers against the
// real engine, short of a DOM (the UI components are unchanged and already
// tested over these exact domain types).

import {describe, expect, it} from "vitest";
import {formatAmount} from "#lib/domain/money.js";
import type {MixedAmount} from "#lib/domain/money.js";
import {partitionShortPositions, shortPositionNote} from "#lib/holdings/ui/view.js";
import {styleOf} from "#lib/format/amounts.js";
import {formatTotals} from "#lib/journal/rowModel.js";
import {activeScenario, blankLine, cloneScenario, emptyScenario, renderBody, runBody, withQuantity} from "#lib/projections/scenarioModel.js";
import {dec} from "#lib/domain/money.js";
import {ConflictError, LedgelineApi, ValidationError} from "./native";
import {
    decodeAccountReport,
    decodeCashFlowStatement,
    decodeBalanceSheetColumns,
    decodeBalanceSheetReport,
    decodeHoldingsReport,
    decodeHoldingsSeries,
    decodeIncomeStatementReport,
    decodeInsightsReport,
    decodeJournalInfo,
    decodePeriodReport,
    decodeProjection,
    decodeProjectionIndex,
    decodeRenderedEntry,
    decodeSaasReport,
    decodeScenarioFile,
    decodeSectionedReport,
    decodeUiPrefsState,
} from "./nativeDecode";
import {defaultUiPrefs} from "#lib/settings/uiPrefs.js";

const apiUrl = process.env.LEDGELINE_API_URL;
const AS_OF = "2026-07-08"; // pinned like the e2e clock; the journal ends 2026-07-04 so this == "today"

/** The "$" line as the report table renders it (formatTotals → the exact cell string). */
function dollarLine(ma: MixedAmount, styles: ReadonlyMap<string, import("#lib/domain/types.js").AmountStyle>): string | undefined {
    return formatTotals(ma, styles).find((line) => line.text.startsWith("$"))?.text;
}

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live ledgeline-server native reports", () => {
    const url = apiUrl ?? "";

    // The UNVALUED report (`hledger bs -e 2026-07-09 --depth 2`), so the dollar
    // line is only the dollar-denominated balances: the stocks, EUR and the
    // home stay as raw commodity balances on their own lines. Assets
    // include the car at $20,500.00 (its $28,000.00 cost net of accumulated
    // depreciation); Net is negative because the $336,000.00 mortgage lands in
    // dollars while the home it bought does not. Figures $20,500.00 lighter are
    // the stale earlier ones — do not "correct" the assertions back to them.
    it("balance sheet renders Total Assets $68,278.56 and Net $-269,268.36", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeSectionedReport(await new LedgelineApi(url).balanceSheet({asOf: AS_OF, depth: 2}));
        expect(report.asOf).toBe(AS_OF);

        const assets = report.sections.find((s) => s.title === "Assets");
        expect(assets).toBeDefined();
        expect(dollarLine(assets!.total, styles)).toBe("$68,278.56");
        expect(dollarLine(report.grandTotal, styles)).toBe("$-269,268.36");
    });

    it("income statement totals revenues $34,010.00 over the year to date", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeSectionedReport(await new LedgelineApi(url).incomeStatement({from: "2026-01-01", to: AS_OF, depth: 2}));
        const revenues = report.sections.find((s) => s.title === "Revenues");
        expect(revenues).toBeDefined();
        expect(dollarLine(revenues!.total, styles)).toBe("$34,010.00");
    });

    // The two GROUPED statements. These matter more than the flat ones above: the
    // flat reports are pinned byte-for-byte by a golden, whereas these are the
    // reports the /reports page actually renders, and their decoders are the ones
    // carrying the `Amounts`/`prior` present-vs-absent convention that no type
    // system checks across the language boundary.
    it("grouped balance sheet ties out, and market value names the purchase prices it read", async () => {
        const api = new LedgelineApi(url);
        const report = decodeBalanceSheetReport(await api.balanceSheetGrouped({asOf: AS_OF}));
        expect(report.asOf).toBe(AS_OF);
        expect(report.sections.map((s) => s.kind)).toEqual(["assets", "liabilities", "equity"]);
        expect(report.balanced).toBe(true);
        // As recorded (the default) nothing is converted, so nothing is unpriced.
        expect(report.meta?.unpriced).toEqual([]);
        // GLD and TSLA have no `P` directive at any date. Market value reads a
        // purchase price where there is none: GLD's from the dollars its gift
        // was written against, TSLA's from its sale. So nothing is unpriced,
        // and both prices are named.
        const market = decodeBalanceSheetReport(await api.balanceSheetGrouped({asOf: AS_OF, value: "market"}));
        expect(market.balanced).toBe(true);
        expect(market.meta?.unpriced).toEqual([]);
        const fromCosts = (market.meta?.fromCosts ?? []).map((entry) => [entry.commodity, entry.target].join("→"));
        expect(fromCosts).toEqual(expect.arrayContaining(["GLD→$", "TSLA→$"]));
    });

    it("multi-period balance sheet ends a column at each quarter's end and the last at As of", async () => {
        const api = new LedgelineApi(url);
        const sheet = decodeBalanceSheetColumns(await api.balanceSheetColumns({from: "2025-07-01", to: AS_OF, interval: "quarterly"}));
        expect(sheet.kind).toBe("balanceSheetColumns");
        expect(sheet.columns.map((column) => column.to)).toEqual(["2025-09-30", "2025-12-31", "2026-03-31", "2026-06-30", AS_OF]);
        expect(sheet.balanced).toEqual([true, true, true, true, true]);
        // The newest column IS the single-date sheet as of AS_OF.
        const single = decodeBalanceSheetReport(await api.balanceSheetGrouped({asOf: AS_OF}));
        expect(sheet.sections.map((section) => section.total.at(-1))).toEqual(single.sections.map((section) => section.total));
    });

    it("grouped P&L groups by segment, valued, against the prior equal-length window", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeIncomeStatementReport(await new LedgelineApi(url).incomeStatementGrouped({from: "2026-01-01", to: AS_OF, valueIn: "$"}));

        // Untagged journal ⇒ the simple two-box shape, no GAAP ladder.
        expect(report.multiStep).toBe(false);
        expect(report.sections.map((s) => s.kind)).toEqual(["revenue", "opex"]);
        expect(report.sections.map((s) => s.title)).toEqual(["Revenue", "Expenses"]);
        expect(report.sections.flatMap((s) => s.trailing)).toEqual([]);

        // hledger 2.0.99: `is -X '$' --value=then --infer-market-prices -b 2026-01-01
        // -e 2026-07-09 --depth 2`, each posting valued at its own date. Expenses
        // INCLUDE the vehicle write-downs — `expenses:depreciation` is a declared
        // expense account, so the 2026-06-30 $3,500.00 vehicle depreciation is
        // in the current column and the 2025-06-30 $4,000.00 one is in prior.
        const [revenue, expenses] = report.sections;
        expect(dollarLine(revenue.total.current, styles)).toBe("$34,010.00");
        expect(dollarLine(expenses.total.current, styles)).toBe("$28,822.50");
        expect(dollarLine(report.netIncome.current, styles)).toBe("$5,187.50");
        expect(revenue.groups.map((g) => g.name)).toEqual(["Dividends", "Salary"]);
        expect(revenue.groups.every((g) => g.source === "segment")).toBe(true);

        // The prior window is equal-LENGTH, not the prior calendar year:
        // the same command with `-b 2025-06-26 -e 2026-01-01`.
        expect(report.prior).toEqual({from: "2025-06-26", to: "2025-12-31"});
        expect(dollarLine(revenue.total.prior!, styles)).toBe("$39,397.50");
        expect(dollarLine(report.netIncome.prior!, styles)).toBe("$10,395.93");
    });

    it("omits every prior figure, not just the header, when compare=none", async () => {
        const report = decodeIncomeStatementReport(await new LedgelineApi(url).incomeStatementGrouped({from: "2026-01-01", to: AS_OF, compare: "none"}));
        expect(report.prior).toBeNull();
        expect(report.netIncome.prior).toBeUndefined();
        expect(
            report.sections
                .flatMap((s) => [s.total, ...s.groups.flatMap((g) => [g.total, ...g.rows.map((r) => r.amounts)])])
                .every((a) => a.prior === undefined)
        ).toBe(true);
    });

    // Net worth always values, so it always says how: `meta` is always there.
    // The gifted GLD and the TSLA short have no `P` line, so market value reads
    // their purchase prices, and names each the way it was read: GLD in $, though
    // the gift's cost is written on the dollar leg. Everything on the sample
    // lands in dollars, so market value is Show in $ (`hledger -f
    // fixtures/sample.journal bal type:AL -X $ --infer-market-prices`).
    // `report_endpoints.rs` asserts the same on the Rust side; keep the two in step.
    it("net worth values what has no market price from its cost, and names each cost", async () => {
        const market = decodePeriodReport(await new LedgelineApi(url).netWorth({end: AS_OF, interval: "monthly", count: 3}));
        expect(market.buckets[market.buckets.length - 1]).toBe("2026-07");
        const dollars = decodePeriodReport(await new LedgelineApi(url).netWorth({end: AS_OF, interval: "monthly", count: 3, valueIn: "$"}));
        expect(market.totals).toEqual(dollars.totals);
        for (const report of [market, dollars]) {
            expect(report.meta?.unpriced).toEqual([]);
            const fromCosts = (report.meta?.fromCosts ?? []).map((entry) => [entry.commodity, entry.target].join("→"));
            expect(fromCosts).toEqual(expect.arrayContaining(["GLD→$", "TSLA→$"]));
            expect(fromCosts).not.toContain("$→GLD");
        }
    });

    it("cash flow buckets end at the as-of month, and the statement reconciles", async () => {
        const report = decodeCashFlowStatement(await new LedgelineApi(url).cashFlow({end: AS_OF, interval: "monthly", count: 3, depth: 2}));
        expect(report.buckets.map((bucket) => bucket.key)).toEqual(["2026-05", "2026-06", "2026-07"]);
        expect(report.sections.length).toBeGreaterThan(0);
        expect(report.reconciles).toBe(true);
    });

    it("Reports › Accounts decodes: assets as balances, the rest as changes, every row a figure per period", async () => {
        const report = decodeAccountReport(await new LedgelineApi(url).accounts({from: "2026-01-01", to: "2026-06-30", interval: "monthly", depth: 3}));
        expect(report.buckets).toEqual(["2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06"]);
        const readings = Object.fromEntries(report.sections.map((section) => [section.section, section.reading]));
        expect(readings.assets).toBe("balance");
        expect(readings.expenses).toBe("change");
        for (const section of report.sections) for (const row of section.rows) expect(row.values).toHaveLength(6);
        const empty = decodeAccountReport(
            await new LedgelineApi(url).accounts({from: "2026-01-01", to: "2026-06-30", interval: "monthly", depth: 3, empty: true})
        );
        expect(empty.sections.flatMap((s) => s.rows).some((row) => row.account === "expenses:shopping")).toBe(true);
        // The engine lists the commodities present and what they can be shown in: AAPL has $ prices.
        expect(report.commodities?.present).toContain("AAPL");
        expect(report.commodities?.showIn).toContain("$");
        // As recorded: nothing converted, so nothing unpriced or taken from a cost.
        expect(report.meta).toEqual({unpriced: [], fromCosts: []});
    });

    it("Reports › Accounts shows only AAPL, in $: every figure in dollars, the Commodities list unchanged", async () => {
        const window = {from: "2026-01-01", to: "2026-06-30", interval: "monthly", depth: 3} as const;
        const plain = decodeAccountReport(await new LedgelineApi(url).accounts(window));
        const shown = decodeAccountReport(await new LedgelineApi(url).accounts({...window, only: ["AAPL"], valueIn: "$"}));
        const cells = shown.sections.flatMap((s) => s.rows.flatMap((row) => [...row.values, row.summary]));
        for (const cell of cells) expect([...cell.keys()].every((commodity) => commodity === "$")).toBe(true);
        expect(cells.some((cell) => cell.has("$"))).toBe(true);
        expect(shown.commodities).toEqual(plain.commodities);
        expect(shown.meta?.unpriced).toEqual([]);
    });

    it("holdings render AAPL/VTI values, GLD tainted, NVDA absent, TSLA short-and-hidden, partial totals", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeHoldingsReport(await new LedgelineApi(url).holdings({asOf: AS_OF, accounts: "", mode: "include"}));
        expect(report.base).toBe("$");
        const style = styleOf(styles, report.base);
        const fmt = (h: {marketValue: import("#lib/domain/money.js").Dec | null}) =>
            h.marketValue === null ? "—" : formatAmount({commodity: "$", qty: h.marketValue, style});

        const bySymbol = new Map(report.holdings.map((h) => [h.symbol, h]));
        // Sorted market value desc → VTI before AAPL, then the net-short TSLA
        // (−$630.00), then unpriced GLD.
        expect(report.holdings.map((h) => h.symbol)).toEqual(["VTI", "AAPL", "TSLA", "GLD"]);

        const aapl = bySymbol.get("AAPL")!;
        expect(aapl.name).toBe("Apple Inc.");
        expect(aapl.shares).toEqual({m: 195n, p: 1}); // 19.5 shares
        expect(fmt(aapl)).toBe("$5,269.88");
        expect(aapl.price?.date).toBe("2026-06-30");
        expect(formatAmount({commodity: "$", qty: aapl.price!.qty, style})).toBe("$270.25");

        const vti = bySymbol.get("VTI")!;
        expect(fmt(vti)).toBe("$5,282.75");
        expect(vti.basis === null ? "—" : formatAmount({commodity: "$", qty: vti.basis, style})).toBe("$4,693.36");

        // GLD present but tainted (null basis, unpriced). NVDA was fully sold → 0
        // shares → genuinely gone. TSLA is net −2 sh (sold, never bought): the
        // engine reports it, because the balance sheet values those shares.
        expect(bySymbol.get("GLD")!.basis).toBeNull();
        expect(bySymbol.has("NVDA")).toBe(false);
        const tsla = bySymbol.get("TSLA")!;
        expect(tsla.shares).toEqual({m: -2n, p: 0});
        expect(fmt(tsla)).toBe("$-630.00");
        expect(tsla.basis).toBeNull(); // the opening lot was never entered
        expect(tsla.gain).toBeNull();

        // Partial totals: GLD (tainted+unpriced) and TSLA (short) are out of
        // basis/gain; market value carries the short, so it reads $630.00 below
        // the $10,552.63 it showed while the row was withheld. That $9,922.63 is
        // what makes the portfolio agree with the valued balance sheet
        // (hledger `bal assets:broker … --value=end,'$'` → $17,532.38 with cash).
        expect(formatAmount({commodity: "$", qty: report.totals.marketValue, style})).toBe("$9,922.63");
        expect(report.totals.basis === null ? "—" : formatAmount({commodity: "$", qty: report.totals.basis, style})).toBe("$9,039.46");
        expect(report.totals.gain === null ? "—" : formatAmount({commodity: "$", qty: report.totals.gain, style})).toBe("$1,513.17");

        // Warnings explain GLD (twice) + TSLA; both priced holdings are gainers,
        // and the short is in NEITHER ranking (a null gain has nothing to rank).
        expect(report.warnings.map((w) => `${w.symbol}:${w.kind}`)).toEqual(["GLD:unpriced", "GLD:missing-basis", "TSLA:negative-shares"]);
        expect(report.topGainers.map((h) => h.symbol)).toEqual(["AAPL", "VTI"]);
        expect(report.topLosers).toEqual([]);

        // What the /holdings page then does with that report: the short is kept
        // out of the table and accounted for by the note under it. This is the
        // closest check to the rendered page available without a DOM.
        const {shown, hidden} = partitionShortPositions(report.holdings);
        expect(shown.map((h) => h.symbol)).toEqual(["VTI", "AAPL", "GLD"]);
        expect(hidden.map((h) => h.symbol)).toEqual(["TSLA"]);
        expect(shortPositionNote(hidden, (v) => formatAmount({commodity: "$", qty: v, style}))).toBe(
            "1 short position is hidden (TSLA): net shares are negative, so the opening purchase was likely never recorded. " +
                "Its market value ($-630.00) is still counted in the totals above."
        );
    });

    it("holdings series returns a trailing window with a partial basis line (GLD excluded)", async () => {
        const series = decodeHoldingsSeries(await new LedgelineApi(url).holdingsSeries({asOf: AS_OF, mode: "include", interval: "monthly", count: 12}));
        expect(series.base).toBe("$");
        expect(series.points).toHaveLength(12);
        expect(series.hasBasis).toBe(true);
        expect(series.points[series.points.length - 1].label).toBe("Jul 2026");
    });

    // The app bar's label, against the real engine. `/api/journal` is the one
    // native route with no golden fixture — its manifest requires every pinned
    // request to fix its own dates, and this route takes no date at all — so
    // this is where the engine's derivation and the SPA's decoder are checked
    // against each other. `fixtures/sample.journal` opens with an eight-word
    // sentence about the file, which is a description and not a name, so the
    // folder answers instead: both halves of the fallback in one assertion.
    // The projection run: the body the tab builds, through the real
    // engine and the real decoder, with the three statements on it. `asOf` is
    // pinned here — the tab sends none, so the engine's clock would decide.
    // Compare vs actuals through the real engine and the real
    // decoder. Its projected block is a run made on the first actual day, and
    // its actual block is the forward run's lookback columns.
    it("a compare run decodes, and each block is the run it stands for", async () => {
        const api = new LedgelineApi(url);
        const rent = {
            ...withQuantity({...blankLine("rent", "$"), account: "expenses:rent"}, dec(420000, 2)),
            group: "rule:0",
            counter: "assets:bank:checking",
        };
        const scenario = {name: "", created: null, updated: null, lines: [rent], events: [], cash: null, autoRules: [], layout: [], comments: [], fixed: []};
        const window = {interval: "monthly", count: 3, lookback: 2, depth: 2, accounts: {empty: false}, journal: true, compare: true};
        const run = decodeProjection(await api.runProjection({...runBody(scenario, window), asOf: AS_OF}));
        const compare = run.compare;
        expect(compare).not.toBeNull();
        expect(compare?.columns).toBe(2);
        expect(compare?.from).toBe("2026-05-01");
        expect(compare?.incomeStatement.buckets?.map((bucket) => bucket.key)).toEqual(["2026-05", "2026-06", "projected:2026-05", "projected:2026-06"]);
        expect(compare?.incomeStatement.buckets?.map((bucket) => bucket.label)).toEqual(["May 2026", "Jun 2026", "May 2026", "Jun 2026"]);
        // The comparison carries the tabs' readings; the forward ones are not built.
        expect(run.accounts).toBeNull();
        expect(run.journal).toBeNull();
        expect(compare?.journal?.entries.map((entry) => entry.txn.date)).toEqual(["2026-05-01", "2026-06-01"]);
        expect(compare?.accounts?.buckets).toHaveLength(4);

        // The actual block is the forward run's lookback columns.
        expect(compare?.cash.actual).toEqual(run.cash.history);
        expect(compare?.balanceSheet.netWorth.slice(0, 2)).toEqual(run.balanceSheet.netWorth.slice(0, 2));
        expect(compare?.incomeStatement.netIncome.values?.slice(0, 2)).toEqual(run.incomeStatement.netIncome.values?.slice(0, 2));

        // The projected block is a run made on the first actual day.
        const onF = decodeProjection(
            await api.runProjection({...runBody(scenario, {interval: "monthly", count: 2, lookback: 0, depth: 2}), asOf: compare?.from})
        );
        expect(onF.compare).toBeNull();
        expect(compare?.cash.projected).toEqual(onF.cash.values);
        expect(compare?.balanceSheet.netWorth.slice(2)).toEqual(onF.balanceSheet.netWorth);
        expect(compare?.incomeStatement.netIncome.values?.slice(2)).toEqual(onF.incomeStatement.netIncome.values);
    });

    it("a projection run carries the three statements, the cutoff and the defaults", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const rent = {...withQuantity({...blankLine("rent", "$"), account: "expenses:rent"}, dec(420000, 2)), group: "rule:0"};
        const body = {
            ...runBody(
                {name: "", created: null, updated: null, lines: [rent], events: [], cash: null, autoRules: [], layout: [], comments: [], fixed: []},
                {interval: "monthly", count: 3, lookback: 2, depth: 2}
            ),
            asOf: AS_OF,
        };
        const projection = decodeProjection(await new LedgelineApi(url).runProjection(body));

        // sample.journal's last transaction is 2026-07-03, so July is projected.
        expect(projection.actualsEnd).toBe("2026-07-01");
        expect(projection.lookback).toEqual(["2026-05", "2026-06"]);
        expect(projection.projectedFrom).toBe(2);
        expect(projection.balanceSheet.columns.map((c) => c.label)).toEqual(["May 2026", "Jun 2026", "Jul 2026", "Aug 2026", "Sep 2026"]);
        expect(projection.balanceSheet.balanced).toEqual([true, true, true, true, true]);
        // The rent is the forecast's whole net income, rendered the way the
        // income statement renders it.
        const forecast = (projection.incomeStatement.netIncome.values ?? []).slice(projection.projectedFrom);
        expect(forecast.map((ma) => dollarLine(ma, styles))).toEqual(["$-4,200.00", "$-4,200.00", "$-4,200.00"]);
        expect(projection.cashFlow.buckets).toHaveLength(5);
        expect(projection.defaults.lines.get("rule:0")).toBe("assets:bank:checking");
        expect(projection.defaults.gains).toBe("equity:unrealized gains");
        // Not asked for: null, never absent.
        expect(projection.accounts).toBeNull();
        expect(projection.journal).toBeNull();

        // Asked for, the Accounts and Journal readings decode the real engine's bytes.
        const rent3 = {
            ...runBody(
                {name: "", created: null, updated: null, lines: [rent], events: [], cash: null, autoRules: [], layout: [], comments: [], fixed: []},
                {interval: "monthly", count: 3, lookback: 2, depth: 2, accounts: {empty: true}, journal: true}
            ),
            asOf: AS_OF,
        };
        const full = decodeProjection(await new LedgelineApi(url).runProjection(rent3));
        expect(full.accounts?.periods.map((p) => p.label)).toEqual(["May 2026", "Jun 2026", "Jul 2026", "Aug 2026", "Sep 2026"]);
        const rows = full.accounts?.sections.flatMap((section) => section.rows) ?? [];
        // Rent is a flow: each month's change, and the Total last.
        const rentRow = rows.find((row) => row.account === "expenses:rent");
        expect(rentRow?.values.map((ma) => dollarLine(ma, styles))).toEqual([undefined, undefined, "$4,200.00", "$4,200.00", "$4,200.00"]);
        expect(dollarLine(rentRow!.summary, styles)).toBe("$12,600.00");
        expect(full.accounts?.sections.find((section) => section.section === "assets")?.reading).toBe("balance");
        // `empty`: a declared account nothing posts to is still a row.
        expect(rows.some((row) => row.account === "expenses:shopping")).toBe(true);
        expect(full.journal?.entries.map((entry) => entry.txn.date)).toEqual(["2026-07-01", "2026-08-01", "2026-09-01"]);
        expect(full.journal?.entries[0]?.origin).toEqual({kind: "rule", key: "rule:0"});

        // A scenario's `= QUERY` rule rides on the body and the real
        // engine applies it to every projected transaction — 10% of each
        // $4,200 rent, right below the rent posting, tagged as generated.
        const taxed = {
            ...runBody(
                {
                    name: "",
                    created: null,
                    updated: null,
                    lines: [rent],
                    events: [],
                    cash: null,
                    autoRules: [
                        {
                            raw: "= expenses:rent tag:_generated-transaction\n    expenses:rent-tax  *0.1\n    assets:bank:checking\n",
                            query: "",
                            unsupported: null,
                            form: null,
                            block: null,
                            key: "",
                        },
                    ],
                    layout: [],
                    comments: [],
                    fixed: [],
                },
                {interval: "monthly", count: 3, lookback: 2, depth: 2, journal: true}
            ),
            asOf: AS_OF,
        };
        const withTax = decodeProjection(await new LedgelineApi(url).runProjection(taxed));
        for (const entry of withTax.journal?.entries ?? []) {
            const at = entry.txn.postings.findIndex((posting) => posting.account === "expenses:rent");
            const tax = entry.txn.postings[at + 1];
            expect(tax?.account).toBe("expenses:rent-tax");
            expect(dollarLine(new Map(tax!.amounts.map((amount) => [amount.commodity, amount.qty])), styles)).toBe("$420.00");
            expect(tax?.tags.some(([name]) => name === "generated-posting")).toBe(true);
        }
        expect(withTax.journal?.entries).toHaveLength(3);
        expect(withTax.warnings.some((warning) => warning.includes("would also apply"))).toBe(false);
        // `expenses:rent-tax` is new to the journal: a warning names it.
        expect(withTax.warnings.some((warning) => warning.includes("`expenses:rent-tax`"))).toBe(true);

        // The same rule EDITED in the table travels as its form; the engine
        // renders it (forecast-only, the counter as `*-0.1`) and applies it.
        const asForm = {
            ...runBody(
                {
                    name: "",
                    created: null,
                    updated: null,
                    lines: [rent],
                    events: [],
                    cash: null,
                    autoRules: [
                        {
                            raw: "",
                            query: "",
                            unsupported: null,
                            block: null,
                            key: "",
                            edited: true,
                            form: {
                                matchAccount: "expenses:rent",
                                matchAnywhere: false,
                                extraQuery: "",
                                postings: [{account: "expenses:rent-tax", kind: "percent", percent: {m: 10n, p: 0}, amount: null}],
                                counter: "assets:bank:checking",
                                comment: "",
                                forecastOnly: true,
                            },
                        },
                    ],
                    layout: [],
                    comments: [],
                    fixed: [],
                },
                {interval: "monthly", count: 3, lookback: 2, depth: 2, journal: true}
            ),
            asOf: AS_OF,
        };
        const viaForm = decodeProjection(await new LedgelineApi(url).runProjection(asForm));
        for (const entry of viaForm.journal?.entries ?? []) {
            const at = entry.txn.postings.findIndex((posting) => posting.account === "expenses:rent");
            expect(entry.txn.postings[at + 1]?.account).toBe("expenses:rent-tax");
            expect(entry.txn.postings[at + 2]?.account).toBe("assets:bank:checking");
        }
        expect(viaForm.journal?.entries).toHaveLength(3);
        expect(viaForm.warnings.some((warning) => warning.includes("would also apply"))).toBe(false);
    });

    // A file's pieces come through the real decoder, and one
    // entry renders through the writer's own body path — the "Writes:"
    // preview. The asset fixture is the one projection file sample.journal's
    // directory serves.
    it("a scenario file's pieces decode, and an entry renders exactly as a save would write it", async () => {
        const api = new LedgelineApi(url);
        const file = decodeScenarioFile(await api.getProjection("asset-growth-scenario.journal"));
        expect(file.scenario.layout.map((item) => `${item.kind} ${item.key}`)).toEqual([
            "comment comment:0",
            "rule rule:0",
            "comment comment:1",
            "rule rule:1",
        ]);
        expect(file.scenario.comments.map((comment) => comment.style)).toEqual(["note", "note"]);
        const rule = file.scenario.layout[1];
        expect(rule.raw.startsWith("~ monthly  brokerage and savings plan\n")).toBe(true);

        // Re-rendered, it states the same rule: header, every account, the
        // asset tags. The rule does not balance, so — exactly as a save would —
        // it is written with the default counter-account, its
        // postings plain rather than `(virtual)`.
        const text = decodeRenderedEntry(await api.renderProjectionEntry(renderBody(cloneScenario(activeScenario(file.scenario)), "rule:0"))).text;
        expect(text.split("\n")[0]).toBe("~ monthly  brokerage and savings plan");
        for (const account of ["assets:broker:taxable:vti", "assets:bank:savings", "assets:property:home", "expenses:housing:rent"]) {
            expect(text).toContain(`    ${account}  `);
        }
        expect(text).toContain("; growth: 3%/yr, opening: 640000.00");

        // A typed amount is written exactly as typed, minus and all:
        // nothing re-signs it by the account's type.
        const salary = {
            ...withQuantity({...blankLine("salary", "$"), account: "income:salary", counter: "assets:bank:checking"}, dec(-500000, 2)),
            group: "rule:0",
        };
        const signed = decodeRenderedEntry(await api.renderProjectionEntry(renderBody({...emptyScenario(), lines: [salary]}, "rule:0"))).text;
        expect(signed).toBe("~ monthly\n    income:salary  $-5000.00\n    assets:bank:checking\n");

        // A refusal is the writer's own sentence, as a 400.
        const weekly = {...salary, id: "bonus", period: {...salary.period, raw: "weekly"}};
        await expect(api.renderProjectionEntry(renderBody({...emptyScenario(), lines: [salary, weekly]}, "rule:0"))).rejects.toThrow(
            /every line of one rule must share its recurrence/
        );
    });

    // Every run and save now carries the list's layout, and the
    // list writes NEW comment pieces as text for the engine to render.
    it("a run carries the served layout back, and a new section heading renders in the house style", async () => {
        const api = new LedgelineApi(url);
        const file = decodeScenarioFile(await api.getProjection("asset-growth-scenario.journal"));
        const window = {interval: "monthly", count: 3, lookback: 0, depth: 2};
        const run = decodeProjection(await api.runProjection(runBody(cloneScenario(file.scenario), window)));
        expect(run.buckets).toHaveLength(3);

        const heading = {
            ...emptyScenario(),
            comments: [{key: "comment-1", style: "section" as const, raw: "", text: "Capital", edited: true}],
            layout: [{kind: "comment" as const, key: "comment-1", origin: null, disabled: false, attached: "", raw: ""}],
        };
        const text = decodeRenderedEntry(await api.renderProjectionEntry(renderBody(heading, "comment-1"))).text;
        expect(text).toBe(`${";".repeat(22)}\n;; Capital\n`);
    });

    // The listing carries the marker, and the default route refuses
    // what it must BEFORE writing anything. This engine serves the committed
    // fixtures, so nothing here may succeed at a write.
    it("the listing knows the default marker, and the default route refuses a bad target unwritten", async () => {
        const api = new LedgelineApi(url);
        const index = decodeProjectionIndex(await api.listProjections());
        expect(index.defaultSupported).toBe(true);
        await expect(api.setProjectionDefault("../x.journal")).rejects.toBeInstanceOf(ValidationError);
        // Not a projection file: refused in pre-flight, so sample.journal is
        // never opened for writing.
        await expect(api.setProjectionDefault("sample.journal")).rejects.toThrow(/Only a scenario file Ledgeline saved/);
        await expect(api.setProjectionDefault("sample.journal")).rejects.toBeInstanceOf(ValidationError);
    });

    // Insights' first live coverage, and the startup metrics beside
    // it. The default Year-over-year span at the pinned clock is
    // 2024-07-01 … 2026-06-30 (e2e/insights.e2e.ts states the same figures).
    it("insights: the YoY span's headline figures, and sample.journal has holdings", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeInsightsReport(await new LedgelineApi(url).insights({start: "2024-07-01", end: "2026-06-30"}));
        expect(report.period.currStart).toBe("2025-07-01");
        expect(dollarLine(report.revenue.current, styles)).toBe("$68,007.50");
        expect(dollarLine(report.cashBalance.current, styles)).toBe("$49,653.56");
        expect(report.hasHoldings).toBe(true);
        expect(report.movers.length).toBeGreaterThan(0);
    });

    // sample.journal is a household: no `kpi:`, so nothing past tier A is
    // available and the dashboard keeps Net Worth (no Runway, no section).
    it("saas: a household journal offers no startup tiers but still carries tier-A figures", async () => {
        const styles = decodeJournalInfo(await new LedgelineApi(url).journalInfo()).reportStyles;
        const report = decodeSaasReport(await new LedgelineApi(url).saas({start: "2024-07-01", end: "2026-06-30"}));
        expect(report.available).toMatchObject({recurring: false, customers: false, business: false, cogs: false, dimensions: []});
        expect(report.months).toHaveLength(24);
        expect(report.current.month).toBe("2026-06");
        expect(report.current.arr).toBeNull();
        expect(formatAmount({commodity: "$", qty: report.current.revenue, style: styles.get("$")!})).toBe("$68,007.50");
        // Not burning: the household earns more than it spends.
        expect(report.current.runwayMonths).toBeNull();
        expect(report.current.cash).not.toBeNull();
        expect(report.customerMatrix).toBeNull();
    });

    it("saas: an unknown detail is a 400 naming the accepted value", async () => {
        await expect(new LedgelineApi(url).saas({detail: "nope" as "customers"})).rejects.toThrow(/unknown detail 'nope' \(expected customers\)/);
    });

    it("journal info falls back to the fixture folder's name", async () => {
        const info = decodeJournalInfo(await new LedgelineApi(url).journalInfo());
        expect({title: info.title, file: info.file}).toEqual({title: "fixtures", file: "sample.journal"});
    });

    // sample.journal declares `commodity $1,000.00`; the engine must serve it and
    // the decoder must read it, or every amount falls back to as-written precision.
    it("journal info carries the declared commodity styles", async () => {
        const info = decodeJournalInfo(await new LedgelineApi(url).journalInfo());
        expect(info.commodityStyles.get("$")).toEqual({side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]});
    });

    // The whole-journal metadata, against the real engine and the
    // real decoder. sample.journal has 280 transactions (the e2e footer count).
    it("journal info carries the engine's display metadata and account classes", async () => {
        const info = decodeJournalInfo(await new LedgelineApi(url).journalInfo());
        expect(info.txnCount).toBe(280);
        expect(info.dominantCommodity).toBe("$");
        expect(info.reportStyles.get("$")?.precision).toBe(2);
        expect(info.firstDate !== null && info.lastDate !== null && info.firstDate <= info.lastDate).toBe(true);
        expect(info.accounts.get("assets:bank:checking")?.type).toBe("cash");
        expect(info.generation.length).toBeGreaterThan(0);
    });

    // The harness starts the engine with
    // $LEDGELINE_UI_PREFS_IN_BROWSER (justfile, ci.yml), so no settings file is
    // read or written: GET is the defaults, and a PATCH is checked and echoed
    // but kept nowhere. Against an engine started WITHOUT it, the PATCH half is
    // skipped rather than saving into somebody's ui-prefs.toml.
    it("ui-prefs decodes, and a PATCH is checked and answered in the same shape", async () => {
        const api = new LedgelineApi(url);
        const state = decodeUiPrefsState(await api.getUiPrefs());
        expect(state.prefs).toEqual(defaultUiPrefs());
        expect(state.issues).toEqual([]);
        expect(state.localKeys).toEqual([]);
        if (state.storage !== "browser") return;
        const patched = decodeUiPrefsState(await api.patchUiPrefs({matchWindow: 21, columns: {status: false}}));
        expect(patched.storage).toBe("browser");
        expect(patched.prefs.matchWindow).toBe(21);
        expect(patched.prefs.columns).toEqual({...defaultUiPrefs().columns, status: false});
        expect(decodeUiPrefsState(await api.getUiPrefs()).prefs.matchWindow).toBe(10);
        await expect(api.patchUiPrefs({matchWindow: 0})).rejects.toThrow(ValidationError);
        // Nothing can be kept per ledger while the browser keeps it all.
        await expect(api.pinUiPref("theme", true)).rejects.toThrow(ConflictError);
        await expect(api.pinUiPref("matchWindow" as never, true)).rejects.toThrow(ValidationError);
    });
});
