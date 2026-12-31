// Read-back verification for the xlsx builder: build a workbook,
// serialize it, re-load it with exceljs, and assert title row, headers, cell
// values, and number formats survive the round trip.

import {readFileSync} from "node:fs";
import {describe, expect, it} from "vitest";
import {Workbook, type Worksheet} from "exceljs";
import {decodeBalanceSheetColumns, decodeBalanceSheetReport, decodeIncomeStatementReport} from "#lib/api/nativeDecode.js";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import type {Holding, HoldingsReport} from "#lib/holdings/types.js";
import type {BudgetBar, BudgetReport, CashFlowStatement, CfLine, PeriodReport, SectionedReport} from "#lib/reports/types.js";
import {CLASSIFIED_BALANCE_SHEET, GROUPED_BALANCE_SHEET, UNBALANCED_BALANCE_SHEET} from "#lib/testing/balanceSheetFixture.js";
import {
    BUDGETED_INCOME_STATEMENT,
    GROUPED_INCOME_STATEMENT,
    MULTI_STEP_INCOME_STATEMENT,
    OUTLINED_INCOME_STATEMENT,
    UNCOMPARED_INCOME_STATEMENT,
} from "#lib/testing/incomeStatementFixture.js";
import {
    buildBalanceSheetWorkbook,
    buildBudgetWorkbook,
    buildCashFlowWorkbook,
    buildHoldingsWorkbook,
    buildIncomeStatementWorkbook,
    buildSaasWorkbook,
    buildWorkbook,
    numberFormat,
    SAAS_SHEETS,
} from "./xlsx";
import {CASH_FLOW, CASH_FLOW_TOTAL, cfRow, flow} from "#lib/testing/cashFlowFixture.js";
import type {SaasReport} from "#lib/reports/saasTypes.js";
import {billingReport, householdReport, startupReport, usd as dollars} from "#lib/testing/saasFixture.js";
import {periodsOf} from "#lib/reports/test-helpers.js";

const usd = (cents: number): MixedAmount => new Map([["$", dec(cents, 2)]]);
const amt = (m: number, p: number): MixedAmount => new Map([["$", dec(m, p)]]);

async function readBack(built: Workbook, title: string) {
    const buffer = await built.xlsx.writeBuffer();
    const loaded = new Workbook();
    await loaded.xlsx.load(buffer as never);
    const ws = loaded.getWorksheet(title);
    if (ws === undefined) throw new Error(`worksheet "${title}" missing after round trip`);
    return ws;
}

async function roundTrip(report: SectionedReport | PeriodReport, meta: {title: string; params: string}) {
    return readBack(await buildWorkbook(report, meta), meta.title);
}

describe("UNIT export/xlsx", () => {
    describe("numberFormat", () => {
        it("derives decimals from the Dec's places (capped at 2) and affixes the commodity", () => {
            expect(numberFormat("$", 2)).toBe('"$"#,##0.00');
            expect(numberFormat("EUR", 0)).toBe('#,##0 "EUR"');
            expect(numberFormat("", 3)).toBe("#,##0.00"); // display cap: never more than 2 decimals
        });

        // SEC-13: commodities are journal-derived (user-controlled) and are
        // interpolated into styles.xml. Everything outside the allowlist must
        // degrade to the bare numeric format rather than emit a format code.
        describe("commodity allowlist (SEC-13)", () => {
            it("accepts the currency symbols and ticker shapes it is meant to", () => {
                expect(numberFormat("€", 2)).toBe('"€"#,##0.00');
                expect(numberFormat("£", 2)).toBe('"£"#,##0.00');
                expect(numberFormat("¥", 0)).toBe('"¥"#,##0');
                expect(numberFormat("USD", 2)).toBe('#,##0.00 "USD"');
                expect(numberFormat("AAPL", 2)).toBe('#,##0.00 "AAPL"');
                expect(numberFormat("BRK.B", 2)).toBe('#,##0.00 "BRK.B"'); // `.` is allowlisted
                expect(numberFormat("VTSAX", 4)).toBe('#,##0.00 "VTSAX"');
                expect(numberFormat("0DTE", 2)).toBe('#,##0.00 "0DTE"'); // digits allowed
            });

            // The metacharacters, one case each, plus the
            // quote that the old code tried (and was alone in trying) to escape.
            it.each([
                ["backslash", "US\\D"],
                ["open bracket", "US[D"],
                ["close bracket", "US]D"],
                ["semicolon", "US;D"],
                ["underscore", "US_D"],
                ["asterisk", "US*D"],
                ["at sign", "US@D"],
                ["double quote", 'US"D'],
            ])("rejects %s and falls back to the bare format", (_name, commodity) => {
                expect(numberFormat(commodity, 2)).toBe("#,##0.00");
            });

            it("rejects a crafted section-splitting payload outright", () => {
                // Pre-fix this produced `#,##0.00 "a";;;"` — a format code with
                // attacker-chosen sections and an unbalanced trailing quote.
                expect(numberFormat('a";;;"', 2)).toBe("#,##0.00");
                expect(numberFormat('";[Red]General;"', 2)).toBe("#,##0.00");
            });

            it("rejects other structural and control characters", () => {
                for (const c of ["USD EUR", "US\nD", "US\tD", "US/D", "US?D", "US#D", "US%D", "US-D", "US:D", "US,D", "US(D)"]) {
                    expect(numberFormat(c, 2)).toBe("#,##0.00");
                }
            });

            it("still returns the bare format for an empty commodity", () => {
                expect(numberFormat("", 2)).toBe("#,##0.00");
                expect(numberFormat("", 0)).toBe("#,##0");
            });

            it("keeps the fallback consistent with the requested decimal places", () => {
                expect(numberFormat("US;D", 0)).toBe("#,##0");
                expect(numberFormat("US;D", 1)).toBe("#,##0.0");
                expect(numberFormat("US;D", 9)).toBe("#,##0.00"); // display cap still applies
            });

            it("never emits an unbalanced quote for any single-character commodity", () => {
                // Exhaustive over ASCII: whatever comes back must have an even
                // number of quote characters, i.e. every literal is closed.
                for (let i = 0; i < 128; i += 1) {
                    const fmt = numberFormat(String.fromCharCode(i), 2);
                    const quotes = (fmt.match(/"/g) ?? []).length;
                    expect(quotes % 2, `unbalanced quotes for charCode ${i}: ${fmt}`).toBe(0);
                }
            });
        });
    });

    it("sectioned report: title, params, headers, section rows, totals, numFmt", async () => {
        const report: SectionedReport = {
            asOf: "2026-07-08",
            sections: [
                {
                    title: "Assets",
                    rows: [
                        {account: "assets", depth: 1, own: new Map(), inclusive: usd(123456)},
                        {account: "assets:bank", depth: 2, own: new Map(), inclusive: usd(123456)},
                        {account: "assets:bank:checking", depth: 3, own: usd(123456), inclusive: usd(123456)},
                    ],
                    total: usd(123456),
                },
                {
                    title: "Liabilities",
                    rows: [{account: "liabilities", depth: 1, own: usd(20000), inclusive: usd(20000)}],
                    total: usd(20000),
                },
            ],
            grandTotal: usd(103456),
        };
        const ws = await roundTrip(report, {title: "Balance Sheet", params: "as of 2026-07-08, depth 3"});

        expect(ws.getCell("A1").value).toBe("Balance Sheet");
        expect(ws.getCell("A1").font.bold).toBe(true);
        expect(ws.getCell("A2").value).toBe("as of 2026-07-08, depth 3");
        expect([ws.getCell("A4").value, ws.getCell("B4").value]).toEqual(["Account", "Amount"]);
        expect(ws.getCell("A4").font.bold).toBe(true);

        // Section content: single-child chain compressed to one row.
        expect(ws.getCell("A5").value).toBe("Assets");
        expect(ws.getCell("A6").value).toBe("assets:bank:checking");
        expect(ws.getCell("B6").value).toBe(1234.56);
        expect(ws.getCell("B6").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("A7").value).toBe("Total Assets");
        expect(ws.getCell("B7").value).toBe(1234.56);
        expect(ws.getCell("A8").value).toBe("Liabilities");
        expect(ws.getCell("A9").value).toBe("liabilities");
        expect(ws.getCell("B9").value).toBe(200);
        expect(ws.getCell("A10").value).toBe("Total Liabilities");
        expect(ws.getCell("A11").value).toBe("Net");
        expect(ws.getCell("B11").value).toBe(1034.56);
        expect(ws.getCell("B11").font.bold).toBe(true);
    });

    it("period report: bucket header labels, per-bucket values, Net totals row", async () => {
        const report: PeriodReport = {
            buckets: ["2026-06", "2026-07"],
            periods: periodsOf(["2026-06", "2026-07"]),
            rows: [
                {account: "assets", depth: 1, values: [usd(-5000), usd(10050)]},
                {account: "assets:bank", depth: 2, values: [usd(-5000), usd(10050)]},
            ],
            totals: [usd(-5000), usd(10050)],
        };
        const ws = await roundTrip(report, {title: "Cash Flow", params: "last 2 monthly periods ending 2026-07-08, depth 2"});

        expect([ws.getCell("A4").value, ws.getCell("B4").value, ws.getCell("C4").value]).toEqual(["Account", "Jun 2026", "Jul 2026"]);
        // chain compressed to the single leaf row
        expect(ws.getCell("A5").value).toBe("assets:bank");
        expect(ws.getCell("B5").value).toBe(-50);
        expect(ws.getCell("C5").value).toBe(100.5);
        expect(ws.getCell("C5").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("A6").value).toBe("Net");
        expect(ws.getCell("B6").value).toBe(-50);
        expect(ws.getCell("C6").value).toBe(100.5);
    });

    // FE-6: the cell value must be the number the SCREEN shows. Excel applying
    // the number format to an unrounded float re-rounds a BINARY approximation
    // (1005/1e3 is stored as 1.00499999999999989…), so it printed 1.00 where
    // formatDec printed 1.01. These three mantissas are exactly the half-way
    // cases that expose it.
    describe("exact decimal rounding at the export boundary", () => {
        it.each([
            [1005, 1.01, "1.01"],
            [1015, 1.02, "1.02"],
            [-1005, -1.01, "-1.01"],
        ])("writes %i/1e3 as %f, matching the screen's %s", async (mantissa, expected) => {
            const report: PeriodReport = {
                buckets: ["2026-07"],
                periods: periodsOf(["2026-07"]),
                rows: [{account: "assets", depth: 1, values: [amt(mantissa, 3)]}],
                totals: [amt(mantissa, 3)],
            };
            const ws = await roundTrip(report, {title: "Cash Flow", params: "p"});
            expect(ws.getCell("B5").value).toBe(expected);
            expect(ws.getCell("B5").numFmt).toBe('"$"#,##0.00'); // still two places: the ROUNDING moved, not the format
            expect(ws.getCell("B6").value).toBe(expected); // the Net row too
        });

        it("rounds the multi-commodity TEXT fallback on the Dec, not via toFixed on a float", async () => {
            const mixed: MixedAmount = new Map([
                ["$", dec(1005, 3)],
                ["EUR", dec(-1005, 3)],
            ]);
            const report: PeriodReport = {
                buckets: ["2026"],
                periods: periodsOf(["2026"]),
                rows: [{account: "assets", depth: 1, values: [mixed]}],
                totals: [new Map()],
            };
            const ws = await roundTrip(report, {title: "Net Worth", params: "p"});
            expect(ws.getCell("B5").value).toBe("1.01 $, -1.01 EUR"); // was "1.00 $, -1.00 EUR"
        });

        it("does not silently drop a sub-cent value to zero", async () => {
            const report: PeriodReport = {
                buckets: ["2026"],
                periods: periodsOf(["2026"]),
                rows: [{account: "assets", depth: 1, values: [amt(12345, 8)]}],
                totals: [amt(12345, 8)],
            };
            const ws = await roundTrip(report, {title: "Net Worth", params: "p"});
            expect(ws.getCell("B5").value).toBe(0.00012345); // was 0.00012345 shown through a 2-place format, i.e. "0.00"
            expect(ws.getCell("B5").numFmt).toBe('"$"#,##0.00000000');
        });
    });

    it("multi-commodity cells fall back to text; empty cells write 0", async () => {
        const mixed: MixedAmount = new Map([
            ["EUR", dec(1000, 2)],
            ["$", dec(2500, 2)],
        ]);
        const report: PeriodReport = {
            buckets: ["2026"],
            periods: periodsOf(["2026"]),
            rows: [{account: "assets", depth: 1, values: [mixed]}],
            totals: [new Map()],
        };
        const ws = await roundTrip(report, {title: "Net Worth", params: "last 1 yearly periods ending 2026-07-08"});
        expect(ws.getCell("B5").value).toBe("25.00 $, 10.00 EUR"); // sorted by commodity ("$" < "EUR")
        expect(ws.getCell("B6").value).toBe(0);
    });

    // The balance sheet is valued into ONE commodity, so its Amount
    // column is finally real numbers with a number format instead of the
    // comma-joined text fallback. What could not be valued goes in its own
    // column rather than disappearing.
    describe("grouped balance-sheet workbook", () => {
        const report = decodeBalanceSheetReport(GROUPED_BALANCE_SHEET);
        const build = (r = report) => buildBalanceSheetWorkbook(r, {title: "Balance Sheet", params: "as of 2026-07-08, depth 3"});
        const column = (ws: Worksheet, from: number, count: number, col = 1) => Array.from({length: count}, (_, i) => ws.getCell(from + i, col).value);

        it("lays out a coloured section header, bold groups, indented accounts, a ruled total", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            expect(ws.getCell("A1").value).toBe("Balance Sheet");
            expect([ws.getCell("A4").value, ws.getCell("B4").value, ws.getCell("C4").value]).toEqual(["Account", "Amount ($)", "Other commodities"]);

            expect(column(ws, 5, 9)).toEqual([
                "Assets",
                "Cash and cash equivalents",
                // The engine's outline labels, exactly as on screen.
                "Checking",
                "Savings",
                "Eur",
                "Investments",
                "Taxable",
                "Total Assets",
                null, // a blank row between boxes, matching the gap on screen
            ]);

            // The section header is filled, not merely bold.
            expect(ws.getCell("A5").fill).toMatchObject({type: "pattern", fgColor: {argb: "FF14532D"}});
            expect(ws.getCell("A5").font.bold).toBe(true);
            expect(ws.getCell("A6").font.bold).toBe(true); // group row
            expect(ws.getCell("A8").alignment?.indent).toBe(2); // account row, indented under its group
            expect(ws.getCell("A8").note).toBe("assets:bank:savings"); // the full path behind the label
            expect(ws.getCell("A12").border?.top?.style).toBe("thin"); // the subtotal rule
        });

        it("writes every figure as a real number rounded exactly as the screen rounds it", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            expect(ws.getCell("B6").value).toBe(42450.24);
            expect(ws.getCell("B6").numFmt).toBe('"$"#,##0.00');
            expect(ws.getCell("B7").value).toBe(28292.81);
            // FE-6: $17,162.375 exactly. Rounded on the Dec (half away from zero)
            // before it becomes a float, so the workbook cannot print .37 where
            // the screen printed .38.
            expect(ws.getCell("B10").value).toBe(17162.38);
            expect(ws.getCell("B12").value).toBe(59612.62); // $59,612.615
            expect(ws.getCell("B12").font.bold).toBe(true);
        });

        it("surfaces the commodities the valuation could not convert instead of dropping them", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            // GLD and TSLA have no `P` directive in the fixture journal. They are
            // not in the Amount column and they must not be nowhere.
            expect(ws.getCell("C10").value).toBe("5 GLD, -2 TSLA");
            expect(ws.getCell("C12").value).toBe("5 GLD, -2 TSLA");
            expect(ws.getCell("C12").font.bold).toBe(true);
        });

        it("writes a real $0.00 for a line with no base-commodity part", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            // "Transfers" is 5 GLD and no dollars. A blank cell would read as
            // "no data" rather than "no dollars".
            expect(ws.getCell("A22").value).toBe("Transfers");
            expect(ws.getCell("B22").value).toBe(0);
            expect(ws.getCell("B22").numFmt).toBe('"$"#,##0.00');
            expect(ws.getCell("C22").value).toBe("5 GLD");
        });

        it("degrades to the shared text fallback under a bare Amount header when there is no base", async () => {
            // The same no-base shape the screen's own test mounts: `base` is
            // `Option<Commodity>` on the wire and arrives null for a journal
            // with no base commodity. There is then no figure to promote and no
            // leftovers to demote, so `setBsAmount` hands every cell to
            // `setAmount` and the header drops the "($)".
            const ws = await readBack(await build(decodeBalanceSheetReport({...(GROUPED_BALANCE_SHEET as object), base: null})), "Balance Sheet");

            expect([ws.getCell("A4").value, ws.getCell("B4").value]).toEqual(["Account", "Amount"]); // bare: no commodity to parenthesize

            // A single-commodity line is still a real number with its format…
            expect(ws.getCell("B6").value).toBe(42450.24);
            expect(ws.getCell("B6").numFmt).toBe('"$"#,##0.00');
            // …including one whose only commodity is no currency at all — the
            // sole commodity leads, exactly as the screen's `amountCell`
            // promotes the first in sort order.
            expect(ws.getCell("A22").value).toBe("Transfers");
            expect(ws.getCell("B22").value).toBe(5);
            expect(ws.getCell("B22").numFmt).toBe('#,##0 "GLD"');
            // A multi-commodity line joins every commodity in the ONE Amount
            // cell, sorted, rounded on the Dec — the same figures the screen
            // renders as headline-plus-footnotes for this fixture.
            expect(ws.getCell("B10").value).toBe("17162.38 $, 5 GLD, -2 TSLA");
            expect(ws.getCell("B12").value).toBe("59612.62 $, 5 GLD, -2 TSLA"); // Total Assets
            expect(ws.getCell("B24").value).toBe("42998.91 $, -933.25 EUR"); // Retained earnings
            // And the extras column is written NOWHERE: the leftovers are in the
            // Amount cells, and repeating them would print them twice. (Each of
            // these C cells carries text when base is "$" — see the tests above.)
            for (const row of [10, 12, 22, 24, 35]) expect(ws.getCell(row, 3).value, `C${row}`).toBeNull();
        });

        it("writes the computed equity lines, which have a total and no accounts", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            expect(column(ws, 19, 8)).toEqual([
                "Equity",
                "Opening",
                "Opening", // the group's one account, under its own label
                "Transfers",
                "Transfers",
                "Retained earnings", // computed: no account rows beneath it
                "Valuation adjustment",
                "Total Equity",
            ]);
            expect(ws.getCell("B24").value).toBe(42998.91);
            expect(ws.getCell("C24").value).toBe("-933.25 EUR");
        });

        it("ends with the same tie-out the screen shows, and freezes the header", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            expect(column(ws, 28, 7)).toEqual([
                "Total Assets",
                "Total Liabilities",
                "Total Equity",
                "Liabilities + Equity",
                "Total Assets",
                "Balanced",
                null, // nothing after the verdict: no net-worth line, as on screen
            ]);
            expect(ws.getCell("A35").value).toBeNull(); // where net worth used to sit, after a blank row
            expect(ws.getCell("A28").border?.top?.style).toBe("medium");
            expect(ws.getCell("A31").border?.top?.style).toBe("thin"); // the tie-out rule
            expect(ws.views[0]).toMatchObject({state: "frozen", ySplit: 4});
        });

        it("sums Liabilities + equity from the exact Decs, so it ties to Total assets", async () => {
            const ws = await readBack(await build(), "Balance Sheet");

            // $531.15 + $59,081.465 = $59,612.615 → $59,612.62, the same cell
            // Total assets holds. The unpriced holdings tie out too and must be
            // on the tie-out rows, not only up in the boxes.
            expect(ws.getCell("B31").value).toBe(59612.62);
            expect(ws.getCell("C31").value).toBe("5 GLD, -2 TSLA");
            expect(ws.getCell("B32").value).toBe(59612.62);
        });

        it("writes the check line when it is non-zero, at a precision that shows the imbalance", async () => {
            const ws = await readBack(await build(decodeBalanceSheetReport(UNBALANCED_BALANCE_SHEET)), "Balance Sheet");

            // The two tie-out figures still PRINT the same $59,612.62 — the
            // imbalance is half a cent. The verdict comes from the engine's exact
            // `check`, which is why the workbook says so anyway.
            expect(ws.getCell("B31").value).toBe(59612.62);
            expect(ws.getCell("B32").value).toBe(59612.62);
            expect(ws.getCell("A33").value).toBe("Out of balance (assets − liabilities − equity)");
            // Half a cent, rounded away from zero to $0.01 — visible, rather than
            // rounded into the $0.00 that would read as balanced.
            expect(ws.getCell("B33").value).toBe(0.01);
            expect(ws.getCell("A33").font.bold).toBe(true);
        });

        // The current/non-current axis. Indentation is the workbook's only
        // structural language, so it is what has to carry the hierarchy the
        // screen carries with type: heading over group over account.
        describe("current / non-current bands", () => {
            const classified = () => build(decodeBalanceSheetReport(CLASSIFIED_BALANCE_SHEET));

            it("heads each band and closes it with the engine's own subtotal", async () => {
                const ws = await readBack(await classified(), "Balance Sheet");

                expect(column(ws, 5, 15)).toEqual([
                    "Assets",
                    "Current",
                    "Cash and cash equivalents",
                    "Checking",
                    "Savings",
                    "Accounts receivable",
                    "Accounts receivable",
                    "Total current assets",
                    "Non-current",
                    "Property",
                    "House",
                    "Long-term investments",
                    "Ira",
                    "Total non-current assets",
                    "Total Assets", // the section total, below both bands
                ]);
            });

            it("writes the band subtotals as real numbers, from the engine and not from the group cells", async () => {
                const ws = await readBack(await classified(), "Balance Sheet");

                expect(ws.getCell("B12").value).toBe(62500); // Total current assets
                expect(ws.getCell("B18").value).toBe(537500); // Total non-current assets
                expect(ws.getCell("B19").value).toBe(600000); // the section total, still the whole
                expect(ws.getCell("A12").font.bold).toBe(true);
                expect(ws.getCell("A12").border?.top?.style).toBe("thin"); // ruled like a subtotal
            });

            it("indents the band, then its groups, then their accounts", async () => {
                const ws = await readBack(await classified(), "Balance Sheet");

                expect(ws.getCell("A6").alignment?.indent).toBe(1); // "Current"
                expect(ws.getCell("A7").alignment?.indent).toBe(2); // a group inside it
                expect(ws.getCell("A8").alignment?.indent).toBe(3); // an account inside that
                expect(ws.getCell("A12").alignment?.indent).toBe(1); // the band's subtotal, back at its heading
            });

            it("leaves equity unbanded and its groups where they have always been", async () => {
                const ws = await readBack(await classified(), "Balance Sheet");

                // Equity's groups sit at indent 1 — the unbanded level — in the
                // same workbook where the other two boxes are at 2.
                expect(column(ws, 34, 5)).toEqual(["Equity", "Opening", "Opening", "Retained earnings", "Total Equity"]);
                expect(ws.getCell("A35").alignment?.indent).toBe(1);
                expect(ws.getCell("A36").alignment?.indent).toBe(2);
            });

            // The adaptive guarantee, in the workbook: the untagged layout is
            // pinned cell-for-cell by the tests above this describe, which still
            // pass unchanged. This one states the claim outright.
            it("writes no band rows at all for a journal that classifies nothing", async () => {
                const ws = await readBack(await build(), "Balance Sheet");
                const labels = column(ws, 5, 40);

                expect(labels).not.toContain("Current");
                expect(labels).not.toContain("Non-current");
                expect(labels.filter((v) => typeof v === "string" && v.startsWith("Total current"))).toEqual([]);
                expect(ws.getCell("A6").alignment?.indent).toBe(1); // groups stay at the unbanded level
            });
        });

        it("writes 'Balanced' for sub-cent cost dust, agreeing with the page it came from", async () => {
            // Same `bsSummary` as the screen, so the workbook cannot reach a
            // different conclusion from the same report — including on the
            // non-empty-but-balanced `check` a journal of fractional lots yields.
            const dusty = {...(GROUPED_BALANCE_SHEET as object), check: {$: {mantissa: "22797", places: 7}}, balanced: true};
            const ws = await readBack(await build(decodeBalanceSheetReport(dusty)), "Balance Sheet");

            expect(ws.getCell("A33").value).toBe("Balanced");
            expect(ws.getCell("B33").value).toBeNull();
        });

        it("writes an outline heading with no figure and its path as a note", async () => {
            // The cash group as two banks: `Bank A` and `Bank B` each head
            // their checking and savings.
            const raw = JSON.parse(JSON.stringify(GROUPED_BALANCE_SHEET)) as {sections: {groups: {rows: unknown[]}[]}[]};
            const usd = (cents: string) => ({$: {mantissa: cents, places: 2}});
            const line = (kind: string, label: string, account: string, level: number, cents: string) => ({kind, label, account, level, amount: usd(cents)});
            raw.sections[0].groups[0].rows = [
                line("heading", "Bank A", "assets:bank:a", 0, "3000"),
                line("account", "Checking", "assets:bank:a:checking", 1, "1000"),
                line("account", "Savings", "assets:bank:a:savings", 1, "2000"),
                line("heading", "Bank B", "assets:bank:b", 0, "7000"),
                line("account", "Checking", "assets:bank:b:checking", 1, "3000"),
                line("account", "Savings", "assets:bank:b:savings", 1, "4000"),
            ];
            const ws = await readBack(await build(decodeBalanceSheetReport(raw)), "Balance Sheet");

            expect(column(ws, 7, 6)).toEqual(["Bank A", "Checking", "Savings", "Bank B", "Checking", "Savings"]);
            expect([ws.getCell("A7").alignment?.indent, ws.getCell("A8").alignment?.indent]).toEqual([2, 3]);
            expect(ws.getCell("B7").value).toBeNull(); // the heading's subtree sum is never printed
            expect(ws.getCell("B8").value).toBe(10);
            expect([ws.getCell("A7").note, ws.getCell("A11").note]).toEqual(["assets:bank:a", "assets:bank:b:checking"]);
        });
    });

    // The Reports tab's multi-period sheet: the same
    // template with one figure column per period end, from the engine's own
    // golden, so the column count and order are the wire's.
    describe("multi-period balance-sheet workbook", () => {
        const sheet = decodeBalanceSheetColumns(
            JSON.parse(readFileSync(new URL("../../../../fixtures/native/v1/balancesheet-columns.json", import.meta.url), "utf8"))
        );
        const build = () => buildBalanceSheetWorkbook(sheet, {title: "Balance Sheet", params: "2026-04-15 to 2026-07-08, monthly"});

        it("heads one figure column per period, then the newest column's leftovers", async () => {
            const ws = await readBack(await build(), "Balance Sheet");
            const heads = Array.from({length: 6}, (_, i) => ws.getCell(4, i + 1).value);
            expect(heads).toEqual(["Account", "Apr 2026 ($)", "May 2026 ($)", "Jun 2026 ($)", "Jul 2026 ($)", "Other commodities (Jul 2026)"]);
            // The section header's fill spans every column.
            expect(ws.getCell(5, 6).fill).toMatchObject({type: "pattern", fgColor: {argb: "FF14532D"}});
        });

        it("writes each column's figure under its own period, and the tie-out per column", async () => {
            const ws = await readBack(await build(), "Balance Sheet");
            const rowOf = (label: string): number => {
                for (let row = 5; row < 200; row += 1) if (ws.getCell(row, 1).value === label) return row;
                throw new Error(`no ${label} row`);
            };
            const total = rowOf("Total Assets");
            // Shown in $ (`valueIn=$`): $526,141.78 at the end of April … $547,858.62 as of July 8, rounded as
            // the screen rounds (`hledger bs -X '$' --infer-market-prices -e 2026-06-01` prints May's
            // $528,111.465 half-even, as .46).
            expect([2, 3, 4, 5].map((col) => ws.getCell(total, col).value)).toEqual([526141.78, 528111.47, 549733.62, 547858.62]);
            // GLD and TSLA, which no `P` line prices, are valued at the prices their
            // costs imply, so nothing is left over in the newest column.
            expect(ws.getCell(total, 6).value).toBeNull();
            // Every column balances, so the verdict row says so once.
            const verdict = rowOf("Balanced");
            expect(ws.getCell(verdict, 2).value).toBeNull();
        });
    });

    // The income statement is valued into ONE commodity and compares
    // against a prior window, so its money columns are real numbers with a number
    // format and its percentage column is a real percent — not pre-rendered text.
    describe("grouped income-statement workbook", () => {
        const report = decodeIncomeStatementReport(GROUPED_INCOME_STATEMENT);
        const build = (r = report) => buildIncomeStatementWorkbook(r, {title: "Income Statement", params: "2026-01-01 to 2026-07-08"});
        const column = (ws: Worksheet, from: number, count: number, col = 1) => Array.from({length: count}, (_, i) => ws.getCell(from + i, col).value);

        it("lays out a coloured section header, bold groups, indented accounts, a ruled total", async () => {
            const ws = await readBack(await build(), "Income Statement");

            expect(ws.getCell("A1").value).toBe("Income Statement");
            // The prior column is headed with its own DATES: the previous
            // equal-length window is not a period a reader can infer from the
            // range in the title.
            expect(column(ws, 4, 5, 1).length).toBe(5);
            expect([ws.getCell("A4").value, ws.getCell("B4").value, ws.getCell("C4").value, ws.getCell("D4").value, ws.getCell("E4").value]).toEqual([
                "Account",
                "Amount ($)",
                "2025-06-26 … 2025-12-31",
                "% change",
                "Other commodities",
            ]);

            expect(column(ws, 5, 8)).toEqual([
                "Revenue",
                // Groups sort by name, so Dividends precedes Salary — the
                // engine's order, not `hledger is`'s. See the fixture's note.
                "Dividends",
                // The group's one account, by its outline label.
                "Dividends",
                "Salary",
                "Salary",
                "Total Revenue",
                null, // a blank row between boxes, matching the gap on screen
                "Expenses",
            ]);

            // The section header is filled, not merely bold.
            expect(ws.getCell("A5").fill).toMatchObject({type: "pattern", fgColor: {argb: "FF14532D"}});
            expect(ws.getCell("A5").font.bold).toBe(true);
            expect(ws.getCell("A6").font.bold).toBe(true); // group row
            expect(ws.getCell("A7").alignment?.indent).toBe(2); // account row, indented under its group
            // The full account path rides on every outline label as a cell note:
            // the workbook's version of the screen's hover.
            expect(ws.getCell("A7").note).toBe("income:dividends");
            expect(ws.getCell("A6").note).toBeUndefined(); // the group row is not an account
            expect(ws.getCell("A10").border?.top?.style).toBe("thin"); // the subtotal rule
            expect(ws.views[0]).toMatchObject({state: "frozen", ySplit: 4});
        });

        it("writes every figure as a real number rounded exactly as the screen rounds it", async () => {
            const ws = await readBack(await build(), "Income Statement");

            expect(ws.getCell("B10").value).toBe(34010); // Total Revenue
            expect(ws.getCell("B10").numFmt).toBe('"$"#,##0.00');
            expect(ws.getCell("C10").value).toBe(39397.5); // the prior window's
            // Row 35: the outline's rows end at Utilities' one account.
            expect(ws.getCell("B35").value).toBe(28824.79); // Total Expenses
            expect(ws.getCell("C35").value).toBe(28994.53);
            expect(ws.getCell("B35").font.bold).toBe(true);
        });

        it("writes the % change as a real percent, not as pre-rendered text", async () => {
            const ws = await readBack(await build(), "Income Statement");

            // Excel's % format multiplies by 100, so -0.006 renders "-0.6%" — and
            // stays sortable, chartable and re-totalable, which "-0.6%" as a
            // string is not. Expenses $28,824.79 against $28,994.53.
            expect(ws.getCell("D35").value).toBe(-0.006);
            expect(ws.getCell("D35").numFmt).toBe("0.0%");
            expect(ws.getCell("D10").value).toBe(-0.137); // revenue, against $39,397.50
            // …and it is free of the float noise `pct / 100` would leave behind:
            // Utilities fell 11.3%, which that division stores as
            // -0.11300000000000002.
            const utilities = column(ws, 1, 40).indexOf("Utilities") + 1;
            expect(String(ws.getCell(utilities, 4).value)).toBe("-0.113");
            // A line with nothing in the prior period has no change: an EMPTY
            // cell, not 0.0% and not a division artefact.
            const unknown = column(ws, 1, 40).indexOf("Unknown") + 1;
            expect(ws.getCell(unknown, 4).value).toBeNull();
        });

        it("prints a lone child as one row under its own label, as the screen does", async () => {
            const ws = await readBack(await build(), "Income Statement");

            // `expenses:housing:rent` is Housing's only account: the engine's
            // outline prints it as one `Rent` row, no `Housing` heading over it.
            expect(column(ws, 18, 2)).toEqual(["Housing", "Rent"]);
            expect(ws.getCell("A19").note).toBe("expenses:housing:rent");
        });

        it("indents the engine's outline by level, a heading with no figure", async () => {
            const ws = await readBack(await build(decodeIncomeStatementReport(OUTLINED_INCOME_STATEMENT)), "Income Statement");
            const at = column(ws, 1, 40).indexOf("Travel") + 1;

            expect(column(ws, at, 5)).toEqual(["Travel", "Flights", "Lodging", "Lodging (other)", "Hotels"]);
            expect([1, 2, 3, 4].map((i) => ws.getCell(at + i, 1).alignment?.indent)).toEqual([2, 2, 3, 3]);
            // The heading prints its label only: its subtree is already in the
            // rows under it and in the group's total, so a figure would count it twice.
            expect(ws.getCell(at + 2, 2).value).toBeNull();
            expect(ws.getCell(at + 2, 1).note).toBe("expenses:travel:lodging");
            expect([ws.getCell(at + 1, 2).value, ws.getCell(at + 3, 2).value, ws.getCell(at + 4, 2).value]).toEqual([412.8, 43.6, 200]);
            expect(ws.getCell(at + 4, 1).note).toBe("expenses:travel:lodging:hotels");
            // The group row still carries the group total.
            expect(ws.getCell(at, 2).value).toBe(656.4);
        });

        it("adds an italic Budget column after Amount, a ruled Total row and the footnote", async () => {
            const ws = await readBack(await build(decodeIncomeStatementReport(BUDGETED_INCOME_STATEMENT)), "Income Statement");
            expect([1, 2, 3, 4].map((col) => ws.getCell(4, col).value)).toEqual(["Account", "Amount ($)", "Budget ($)", "Other commodities"]);
            expect(ws.getCell(4, 3).font?.italic).toBe(true);

            const at = column(ws, 1, 60).indexOf("Travel") + 1;
            expect(column(ws, at, 6)).toEqual(["Travel", "Flights", "Lodging", "Lodging (other)", "Hotels", "Total Lodging"]);
            expect(column(ws, at, 6, 3)).toEqual([800, 500, null, null, null, 300]);
            expect(ws.getCell(at + 1, 3).font?.italic).toBe(true);
            // The Total row: the heading's subtree beside its goal, ruled and bold.
            const total = at + 5;
            expect(ws.getCell(total, 2).value).toBe(243.6);
            expect(ws.getCell(total, 1).font?.bold).toBe(true);
            expect(ws.getCell(total, 1).border?.top?.style).toBe("thin");
            expect(ws.getCell(total, 1).note).toBe("expenses:travel:lodging");

            const labels = column(ws, 1, 60);
            const sectionTotal = labels.indexOf("Total Expenses") + 1;
            expect(ws.getCell(sectionTotal, 3).value).toBe(1000);
            expect(ws.getCell(sectionTotal + 1, 1).value).toBe("Budget for People spans groups: shown in section total only.");
            expect(ws.getCell(sectionTotal + 1, 1).font?.italic).toBe(true);
            const net = labels.indexOf("Net income (revenue − expenses)") + 1;
            expect(ws.getCell(net, 3).value).toBe(-1000);
            // Revenue has no goal: its total's Budget cell stays empty.
            expect(ws.getCell(labels.indexOf("Total Revenue") + 1, 3).value).toBeNull();
        });

        it("writes every group EXPANDED, whatever is collapsed on screen", async () => {
            const ws = await readBack(await build(), "Income Statement");

            // A disclosure triangle is a way to read a long statement on a
            // screen; an exported statement missing the accounts the reader
            // happened to have closed is just an incomplete document.
            expect(column(ws, 22, 4)).toEqual(["Taxes", "Federal", "State", "Transport"]);
        });

        it("keeps a line that ran in only one period, with an explicit zero on the other side", async () => {
            const ws = await readBack(await build(), "Income Statement");

            // `expenses:travel:flights` is current-only, `…:activities` prior-only.
            expect(column(ws, 28, 3)).toEqual(["Activities", "Flights", "Lodging"]);
            expect([ws.getCell("B28").value, ws.getCell("C28").value]).toEqual([0, 39.6]);
            expect([ws.getCell("B29").value, ws.getCell("C29").value]).toEqual([412.8, 0]);
        });

        it("ends on net income, and restates nothing above it", async () => {
            const ws = await readBack(await build(), "Income Statement");

            // A condensed restatement of every section total stood between the
            // last box and this row, and went with the screen's: each of those
            // figures is already a `Total …` row above, so the block was
            // duplicated totals in a document whose whole point is that nothing
            // is printed twice.
            expect(column(ws, 37, 3)).toEqual(["Net income (revenue − expenses)", null, null]);
            expect(ws.getCell("A37").border?.top?.style).toBe("medium");
            // `isSummary` is shared with the view precisely so the workbook cannot
            // claim a different bottom line — or a different margin — from the
            // page it was exported from.
            expect(ws.getCell("B37").value).toBe(5185.21);
            expect(ws.getCell("C37").value).toBe(10402.97);
            expect(ws.getCell("D37").value).toBe(-0.502);
            expect(ws.getCell("A37").font.bold).toBe(true);
        });

        it("writes each section total exactly once, in its own box's footer", async () => {
            const ws = await readBack(await build(), "Income Statement");
            const amounts = Array.from({length: 42}, (_, i) => ws.getCell(i + 1, 2).value);

            // The claim the summary block used to break: the expense total
            // appeared as "Total Expenses" AND as "Less: Expenses" four rows later.
            expect(amounts.filter((v) => v === 28824.79)).toHaveLength(1);
            expect(amounts.filter((v) => v === 34010)).toHaveLength(1);
        });

        describe("a multi-step statement", () => {
            const multi = decodeIncomeStatementReport(MULTI_STEP_INCOME_STATEMENT);
            const buildMulti = () => buildIncomeStatementWorkbook(multi, {title: "Income Statement", params: "2026"});

            it("writes each ladder rung between its boxes, ruled and blank-separated", async () => {
                const ws = await readBack(await buildMulti(), "Income Statement");

                expect(column(ws, 18, 5)).toEqual([
                    "Total Cost of revenue",
                    null, // the rung reads as separate from the box above it
                    "Gross profit",
                    null,
                    "Operating expenses", // …and from the box below it
                ]);
                // A heavier rule than a section total's, because a rung spans
                // everything above it rather than one box.
                expect(ws.getCell("A20").border?.top?.style).toBe("medium");
                expect(ws.getCell("A18").border?.top?.style).toBe("thin");
                expect(ws.getCell("B20").value).toBe(517400);
                // Uncompared, so there is no % change column to write into.
                expect(ws.getCell("C4").value).toBe("Other commodities");
                expect(ws.getCell("C20").value).toBeNull();
            });

            it("orders EBITDA above D&A and Operating income below it", async () => {
                const ws = await readBack(await buildMulti(), "Income Statement");

                expect(ws.getCell("A29").value).toBe("EBITDA");
                expect(ws.getCell("A31").value).toBe("Depreciation & amortization");
                expect(ws.getCell("A36").value).toBe("Operating income");
                // Each rung is a running total of everything printed above it.
                expect([ws.getCell("B29").value, ws.getCell("B36").value]).toEqual([160900, 136900]);
            });

            it("gives every section its own fill, so the boxes are as distinct as on screen", async () => {
                const ws = await readBack(await buildMulti(), "Income Statement");
                const fills = [5, 12, 22, 31, 38, 45, 52].map((row) => (ws.getCell(row, 1).fill as {fgColor?: {argb?: string}}).fgColor?.argb);

                expect(new Set(fills).size).toBe(fills.length);
                expect(fills[0]).toBe("FF14532D"); // revenue, the one green box
            });

            it("writes the mixed `other` box below zero, alone among the sections", async () => {
                const ws = await readBack(await buildMulti(), "Income Statement");

                expect(ws.getCell("A43").value).toBe("Total Other income & expense");
                expect(ws.getCell("B43").value).toBe(-15000);
            });
        });

        it("drops the prior column entirely when the report is not comparing", async () => {
            const ws = await readBack(await build(decodeIncomeStatementReport(UNCOMPARED_INCOME_STATEMENT)), "Income Statement");

            // A blank column headed "Prior" would read as "the prior period was
            // zero" rather than as "there is no prior period", so every column
            // after it shifts — and with no prior there is no % change either.
            expect([ws.getCell("A4").value, ws.getCell("B4").value, ws.getCell("C4").value, ws.getCell("D4").value]).toEqual([
                "Account",
                "Amount ($)",
                "Other commodities",
                null,
            ]);
            expect(ws.getCell("B10").value).toBe(34010);
            expect(ws.getCell("C10").value).toBeNull(); // nothing unconverted on this line
        });

        it("surfaces the commodities the valuation could not convert instead of dropping them", async () => {
            // "unpriced commodities are surfaced, never silently dropped" is the
            // rule the whole redesign rests on, and a workbook that quietly
            // omitted them would be the worst place to break it.
            const unpriced = decodeIncomeStatementReport({
                ...(UNCOMPARED_INCOME_STATEMENT as object),
                netIncome: {current: {$: {mantissa: "538352", places: 2}, GLD: {mantissa: "5", places: 0}}},
            });
            const ws = await readBack(await build(unpriced), "Income Statement");

            expect(ws.getCell("A37").value).toBe("Net income (revenue − expenses)");
            expect(ws.getCell("B37").value).toBe(5383.52);
            expect(ws.getCell("C37").value).toBe("5 GLD"); // no prior and no % here, so the extras are in C
            expect(ws.getCell("D37").value).toBeNull();
        });

        it("attributes each period's unconverted commodities to that period's own column", async () => {
            // 5 GLD unpriced in the current window, 3 GLD in the prior. The
            // screen hangs each figure's extras under the column the figure is
            // in (current under Amount, prior under the dated prior column), so
            // one concatenated cell reading "5 GLD, 3 GLD" said neither which
            // figure belonged to which window nor that the pair was not a
            // typo'd duplicate.
            const unpriced = decodeIncomeStatementReport({
                ...(GROUPED_INCOME_STATEMENT as object),
                netIncome: {
                    current: {$: {mantissa: "538352", places: 2}, GLD: {mantissa: "5", places: 0}},
                    prior: {$: {mantissa: "1088079", places: 2}, GLD: {mantissa: "3", places: 0}},
                },
            });
            const ws = await readBack(await build(unpriced), "Income Statement");

            expect(ws.getCell("A37").value).toBe("Net income (revenue − expenses)");
            expect(ws.getCell("E37").value).toBe("5 GLD"); // the current window's, and ONLY the current window's — not "5 GLD, 3 GLD"
            expect(ws.getCell("F37").value).toBe("3 GLD"); // the prior window's
            // A line with nothing unconverted writes neither cell.
            expect(ws.getCell("E10").value).toBeNull();
            expect(ws.getCell("F10").value).toBeNull();

            // The prior extras column repeats the prior window's DATES, exactly
            // as the prior amount column does: a second bare "Other commodities"
            // header would put the ambiguity back one row up.
            expect(ws.getCell("E4").value).toBe("Other commodities");
            expect(ws.getCell("F4").value).toBe("Other commodities (2025-06-26 … 2025-12-31)");
        });

        it("degrades to the shared text fallback under a bare Amount header when there is no base", async () => {
            // `base` is `Option<Commodity>` on the wire and arrives null for a
            // journal with no base commodity. There is then no figure to promote
            // and no leftovers to demote, so `setIsAmounts` hands every cell to
            // `setAmount` and the header drops the "($)".
            const noBase = decodeIncomeStatementReport({
                ...(GROUPED_INCOME_STATEMENT as object),
                base: null,
                netIncome: {
                    current: {$: {mantissa: "538352", places: 2}, GLD: {mantissa: "5", places: 0}},
                    prior: {$: {mantissa: "1088079", places: 2}, GLD: {mantissa: "3", places: 0}},
                },
            });
            const ws = await readBack(await build(noBase), "Income Statement");

            expect(ws.getCell("B4").value).toBe("Amount"); // bare: there is no commodity to parenthesize

            // A single-commodity line is still a real number with its format…
            expect(ws.getCell("B10").value).toBe(34010);
            expect(ws.getCell("B10").numFmt).toBe('"$"#,##0.00');
            // …and a multi-commodity one joins in ONE cell, per period, sorted
            // and rounded on the Dec — the same figures the screen renders as
            // headline-plus-footnotes for a no-base report.
            expect(ws.getCell("B37").value).toBe("5383.52 $, 5 GLD");
            expect(ws.getCell("C37").value).toBe("10880.79 $, 3 GLD");
            // No base: no single figure to take a change of (`pctChange` is
            // null, as on screen) and NO extras column written — the leftovers are in
            // the Amount cells, and repeating them would print them twice.
            expect(ws.getCell("D37").value).toBeNull();
            expect(ws.getCell("E37").value).toBeNull();
            expect(ws.getCell("F37").value).toBeNull();
        });
    });

    // Interval mode exports the screen's columns — one per bucket,
    // then their Total — with no prior and no percentage.
    describe("interval-mode income-statement workbook", () => {
        const monthly = decodeIncomeStatementReport(JSON.parse(readFileSync("../fixtures/native/v1/incomestatement-grouped-monthly.json", "utf8")));
        const build = () => buildIncomeStatementWorkbook(monthly, {title: "Income Statement", params: "2026-01-01 to 2026-07-08, monthly"});
        const MONTHS = ["Jan 2026", "Feb 2026", "Mar 2026", "Apr 2026", "May 2026", "Jun 2026", "Jul 2026"];

        it("heads a column per bucket, then the Total, then the leftovers — and no % change", async () => {
            const ws = await readBack(await build(), "Income Statement");
            const headers = Array.from({length: 11}, (_, i) => ws.getCell(4, i + 1).value);
            expect(headers).toEqual(["Account", ...MONTHS, "Total ($)", "Other commodities", null]);
        });

        it("writes each bucket and the Total as real numbers, the Total the sum of the row", async () => {
            const ws = await readBack(await build(), "Income Statement");
            const rows = Array.from({length: 60}, (_, i) => i + 1);
            const net = rows.find((row) => ws.getCell(row, 1).value === "Net income (revenue − expenses)");
            expect(net).toBeDefined();
            const at = net ?? 0;
            const months = MONTHS.map((_, i) => ws.getCell(at, i + 2).value as number);
            expect(months.every((value) => typeof value === "number")).toBe(true);
            // `hledger is -X '$' --value=then --infer-market-prices` nets $5,187.50.
            expect(ws.getCell(at, 9).value).toBe(5187.5);
            expect(months.reduce((sum, value) => sum + value, 0)).toBeCloseTo(5187.5, 2);
            // No percentage anywhere in the sheet.
            for (const row of rows) for (let col = 2; col <= 10; col += 1) expect(ws.getCell(row, col).numFmt).not.toBe("0.0%");
        });
    });

    describe("cash-flow workbook Total column", () => {
        const report: PeriodReport = {
            buckets: ["2026-06", "2026-07"],
            periods: periodsOf(["2026-06", "2026-07"]),
            rows: [
                {account: "assets", depth: 1, values: [usd(-5000), usd(10050)], total: usd(5050)},
                {account: "assets:bank", depth: 2, values: [usd(-5000), usd(10050)], total: usd(5050)},
            ],
            totals: [usd(-5000), usd(10050)],
            grandTotal: usd(5050),
        };

        it("adds a Total column, as on screen, when the report carries totals", async () => {
            const ws = await roundTrip(report, {title: "Cash Flow", params: "2026-06-01 to 2026-07-08, monthly, depth 2"});
            expect([ws.getCell("B4").value, ws.getCell("C4").value, ws.getCell("D4").value]).toEqual(["Jun 2026", "Jul 2026", "Total"]);
            expect(ws.getCell("D5").value).toBe(50.5); // assets:bank's total
            expect(ws.getCell("A6").value).toBe("Net");
            expect(ws.getCell("D6").value).toBe(50.5);
            expect(ws.getCell("D6").font.bold).toBe(true);
        });

        it("writes ONE column headed Total for the single-bucket Interval = Total report", async () => {
            const single: PeriodReport = {
                buckets: ["2026-06-01..2026-07-08"],
                periods: periodsOf(["2026-06-01..2026-07-08"]),
                rows: [{account: "assets", depth: 1, values: [usd(5050)], total: usd(5050)}],
                totals: [usd(5050)],
                grandTotal: usd(5050),
            };
            const ws = await roundTrip(single, {title: "Cash Flow", params: "2026-06-01 to 2026-07-08, total, depth 2"});
            expect([ws.getCell("A4").value, ws.getCell("B4").value, ws.getCell("C4").value]).toEqual(["Account", "Total", null]);
            expect(ws.getCell("B5").value).toBe(50.5);
            expect(ws.getCell("C5").value).toBeNull();
        });
    });

    it("holdings workbook: headers, data rows, nulls → empty cells, percent format, honest totals row", async () => {
        const aapl: Holding = {
            symbol: "AAPL",
            name: "Apple Inc.",
            accounts: ["assets:broker"],
            shares: dec(105n, 1), // 10.5
            basis: dec(100000n, 2), // $1,000.00
            firstBasisDate: "2024-05-01",
            price: {qty: dec(20000n, 2), date: "2026-06-30", source: "directive"},
            marketValue: dec(210000n, 2),
            gain: dec(110000n, 2),
            gainPct: 110,
            realised: dec(5000n, 2), // $50 realised by an earlier sale
        };
        const gld: Holding = {
            symbol: "GLD",
            name: "GLD",
            accounts: [],
            shares: dec(5n, 0),
            basis: null,
            firstBasisDate: null,
            price: null,
            marketValue: null,
            gain: null,
            gainPct: null,
            realised: null,
        };
        const report: HoldingsReport = {
            asOf: "2026-07-08",
            base: "$",
            holdings: [aapl, gld],
            closed: [],
            accounts: [], // the scope chooser's options; the workbook does not read them
            // honest: GLD is tainted/unpriced; the realised total also counts a closed position's $30
            totals: {marketValue: dec(210000n, 2), basis: null, gain: null, gainPct: null, realised: dec(8000n, 2)},
            topGainers: [],
            topLosers: [],
            warnings: [],
            liveAt: null,
        };
        const ws = await readBack(await buildHoldingsWorkbook(report, {title: "Holdings", params: "As of 2026-07-08"}), "Holdings");

        expect(ws.getCell("A1").value).toBe("Holdings");
        expect(ws.getCell("A2").value).toBe("As of 2026-07-08");
        const headers = Array.from({length: 11}, (_, i) => ws.getCell(4, i + 1).value);
        expect(headers).toEqual([
            "Name",
            "Symbol",
            "Shares",
            "Basis",
            "First basis",
            "Price",
            "Price date",
            "Market value",
            "Unrealized",
            "Gain %",
            "Realized",
        ]);

        // AAPL data row: shares numFmt from its own precision, money via the base commodity, dates as text.
        expect(ws.getCell("A5").value).toBe("Apple Inc.");
        expect(ws.getCell("B5").value).toBe("AAPL");
        expect(ws.getCell("C5").value).toBe(10.5);
        expect(ws.getCell("C5").numFmt).toBe("#,##0.0");
        expect(ws.getCell("D5").value).toBe(1000);
        expect(ws.getCell("D5").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("E5").value).toBe("2024-05-01");
        expect(ws.getCell("F5").value).toBe(200);
        expect(ws.getCell("G5").value).toBe("2026-06-30");
        expect(ws.getCell("H5").value).toBe(2100);
        expect(ws.getCell("I5").value).toBe(1100);
        expect(ws.getCell("J5").value).toBeCloseTo(1.1, 12); // 110% stored as a real ratio; Excel's % format ×100s it back
        expect(ws.getCell("J5").numFmt).toBe("+0.0%;-0.0%");
        expect(ws.getCell("K5").value).toBe(50);

        // GLD row: every null field is an empty cell, not 0 or an em-dash.
        expect(ws.getCell("A6").value).toBe("GLD");
        expect(ws.getCell("C6").value).toBe(5);
        for (const col of ["D", "E", "F", "G", "H", "I", "J", "K"]) expect(ws.getCell(`${col}6`).value, `${col}6`).toBeNull();

        // Totals row: bold label, values ONLY in Basis, Market value and Realized — and the null basis stays blank.
        expect(ws.getCell("A7").value).toBe("Total (2 holdings)");
        expect(ws.getCell("A7").font.bold).toBe(true);
        expect(ws.getCell("H7").value).toBe(2100);
        expect(ws.getCell("H7").font.bold).toBe(true);
        expect(ws.getCell("K7").value).toBe(80); // the closed position's $30 included
        expect(ws.getCell("K7").font.bold).toBe(true);
        for (const col of ["B", "C", "D", "E", "F", "G", "I", "J"]) expect(ws.getCell(`${col}7`).value, `${col}7`).toBeNull();
    });

    it("holdings workbook: each row in its own currency, and a total per currency when there are two", async () => {
        const row = (symbol: string, currency: string, cents: bigint): Holding => ({
            symbol,
            name: symbol,
            accounts: [],
            shares: dec(1n, 0),
            basis: dec(cents, 2),
            firstBasisDate: null,
            price: {qty: dec(cents, 2), date: "2026-06-30", source: "directive"},
            marketValue: dec(cents, 2),
            gain: dec(0n, 2),
            gainPct: 0,
            realised: null,
            currency,
        });
        const totals = (cents: bigint) => ({marketValue: dec(cents, 2), basis: dec(cents, 2), gain: null, gainPct: null, realised: null});
        const report: HoldingsReport = {
            asOf: "2026-07-08",
            base: "$",
            holdings: [row("VTI", "$", 100000n), row("SAP", "€", 36000n)],
            closed: [],
            accounts: [],
            totals: totals(100000n),
            topGainers: [],
            topLosers: [],
            warnings: [],
            liveAt: null,
            totalsByCurrency: [
                {currency: "$", totals: totals(100000n)},
                {currency: "€", totals: totals(36000n)},
            ],
        };
        const ws = await readBack(await buildHoldingsWorkbook(report, {title: "Holdings", params: "As of 2026-07-08"}), "Holdings");

        expect(ws.getCell("H5").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("H6").value).toBe(360);
        expect(ws.getCell("H6").numFmt).toBe('"€"#,##0.00');
        expect(ws.getCell("F6").numFmt).toBe('"€"#,##0.00');
        expect(ws.getCell("A7").value).toBe("Total in $ (1 holdings)");
        expect(ws.getCell("H7").value).toBe(1000);
        expect(ws.getCell("A8").value).toBe("Total in € (1 holdings)");
        expect(ws.getCell("H8").value).toBe(360);
        expect(ws.getCell("H8").numFmt).toBe('"€"#,##0.00');
    });

    // FE-6: shares are a unit count, not money, and a holding's marketValue has
    // places = shares.p + price.p — routinely above the money cap, which is
    // where the float re-rounding bit hardest.
    it("holdings workbook: fractional units survive, and market value rounds exactly", async () => {
        const btc: Holding = {
            symbol: "BTC",
            name: "Bitcoin",
            accounts: ["assets:crypto"],
            shares: dec(123456n, 8), // 0.00123456 BTC — read "0" under the money cap
            basis: dec(7000n, 2),
            firstBasisDate: "2025-01-02",
            price: {qty: dec(1005n, 3), date: "2026-06-30", source: "directive"}, // sub-cent-sensitive price
            marketValue: dec(1005n, 3), // shares.p + price.p → 3 places; 1.005 → screen "1.01"
            gain: dec(-1015n, 3), // −1.015 → screen "-1.02"
            gainPct: null,
            realised: null,
        };
        const report: HoldingsReport = {
            asOf: "2026-07-08",
            base: "$",
            holdings: [btc],
            closed: [],
            accounts: [],
            totals: {marketValue: dec(1005n, 3), basis: dec(7000n, 2), gain: dec(-1015n, 3), gainPct: null, realised: null},
            topGainers: [],
            topLosers: [],
            warnings: [],
            liveAt: null,
        };
        const ws = await readBack(await buildHoldingsWorkbook(report, {title: "Holdings", params: "As of 2026-07-08"}), "Holdings");

        expect(ws.getCell("C5").value).toBe(0.00123456); // was 0.00123456 under "#,##0.00", i.e. "0.00"
        expect(ws.getCell("C5").numFmt).toBe("#,##0.00000000");
        expect(ws.getCell("F5").value).toBe(1.01); // price: exact half-up, was 1.005 → Excel "1.00"
        expect(ws.getCell("H5").value).toBe(1.01); // market value
        expect(ws.getCell("I5").value).toBe(-1.02); // gain: −1.015 away from zero, was Excel "-1.01"
        expect(ws.getCell("H6").value).toBe(1.01); // totals row
        expect(ws.getCell("H6").numFmt).toBe('"$"#,##0.00');
    });

    // FE-6: the sheet used to end in one "Total" row that summed |income| +
    // |expenses| into a figure shown nowhere on the page, and divided one such
    // sum by another for "% of budget". BudgetTable.svelte renders two
    // sections with two totals; so does the export now.
    describe("budget workbook mirrors the two on-screen sections", () => {
        /** An engine bar: every amount already a magnitude, `remaining` = goal − actual. */
        const bar = (account: string, actual: number, goal: number, income = false): BudgetBar => ({
            account,
            income,
            actual: usd(actual),
            goal: usd(goal),
            pace: usd(goal),
            remaining: usd(goal - actual),
            health: "healthy",
            label: {kind: "onPlan", amount: null},
        });

        // The engine's summary for two months of: salary earned $3,000/mo of a
        // $2,500/mo target, rent $2,000 of $2,000, food $300 of $400.
        const report: BudgetReport = {
            kind: "budget",
            buckets: ["2026-06", "2026-07"],
            periods: periodsOf(["2026-06", "2026-07"]),
            rows: [],
            totals: [],
            summary: {
                from: "2026-06-01",
                to: "2026-07-31",
                asOf: "2026-08-01",
                elapsedDays: 1,
                spanDays: 1,
                sections: [
                    {kind: "revenue", overall: bar("", 600000, 500000, true), bars: [bar("income:salary", 600000, 500000, true)]},
                    {kind: "expense", overall: bar("", 460000, 480000), bars: [bar("expenses:rent", 400000, 400000), bar("expenses:food", 60000, 80000)]},
                ],
            },
        };

        it("writes an Income section then an Expenses section, each with its own total", async () => {
            const ws = await readBack(await buildBudgetWorkbook(report, {title: "Budget", params: "2026-06 – 2026-07"}), "Budget");

            expect(Array.from({length: 5}, (_, i) => ws.getCell(4, i + 1).value)).toEqual(["Account", "Spent", "Budget", "Remaining", "% of budget"]);
            expect(Array.from({length: 7}, (_, i) => ws.getCell(5 + i, 1).value)).toEqual([
                "Income",
                "income:salary",
                "Total Income",
                "Expenses",
                "expenses:rent",
                "expenses:food",
                "Total Expenses",
            ]);
            expect(ws.getCell("A5").font.bold).toBe(true);
            expect(ws.getCell("A8").font.bold).toBe(true);
        });

        it("totals each section on its own scale — never |income| + |expenses|", async () => {
            const ws = await readBack(await buildBudgetWorkbook(report, {title: "Budget", params: "p"}), "Budget");

            // Income: earned $6,000 of a $5,000 target (magnitudes, as the page shows them).
            expect([ws.getCell("B7").value, ws.getCell("C7").value, ws.getCell("D7").value]).toEqual([6000, 5000, -1000]);
            expect(ws.getCell("E7").value).toBe(1.2);
            expect(ws.getCell("B7").font.bold).toBe(true);

            // Expenses: spent $4,600 of $4,800.
            expect([ws.getCell("B11").value, ws.getCell("C11").value, ws.getCell("D11").value]).toEqual([4600, 4800, 200]);
            expect(ws.getCell("E11").value).toBeCloseTo(4600 / 4800, 12);

            // The sheet ends there: no row summing 6000 + 4600 = 10600 against 5000 + 4800 = 9800.
            expect(ws.getCell("A12").value).toBeNull();
            expect(ws.getCell("B12").value).toBeNull();
        });

        it("omits a section entirely when the engine sends none of that type", async () => {
            const expensesOnly: BudgetReport = {
                ...report,
                summary: {...report.summary, sections: report.summary.sections.filter((section) => section.kind === "expense")},
            };
            const ws = await readBack(await buildBudgetWorkbook(expensesOnly, {title: "Budget", params: "p"}), "Budget");
            expect(Array.from({length: 4}, (_, i) => ws.getCell(5 + i, 1).value)).toEqual(["Expenses", "expenses:rent", "expenses:food", "Total Expenses"]);
        });
    });
});

// The statement of cash flows, from the same display model as the
// screen, with every line opened since a workbook has nothing to click.
describe("statement of cash flows workbook", () => {
    const title = "Statement of Cash Flows";
    const build = (report = CASH_FLOW) => buildCashFlowWorkbook(report, {title, params: "2026-01-01 to 2026-03-31, monthly"}, "$");
    const column = (ws: Worksheet, from: number, count: number, col = 1) => Array.from({length: count}, (_, i) => ws.getCell(from + i, col).value);
    /** A cell note's text: exceljs reads a note back as rich text. */
    const noteText = (note: unknown): string | undefined =>
        typeof note === "string" ? note : (note as {texts?: {text: string}[]} | undefined)?.texts?.map((t) => t.text).join("");

    it("heads a column per month, a Total and the other commodities", async () => {
        const ws = await readBack(await build(), title);
        expect(column(ws, 4, 1, 1)).toEqual(["Account"]);
        expect([2, 3, 4, 5, 6].map((col) => ws.getCell(4, col).value)).toEqual(["Jan 2026", "Feb 2026", "Mar 2026", "Total ($)", "Other commodities"]);
        expect(ws.views[0]).toMatchObject({state: "frozen", ySplit: 4});
    });

    it("lists each section with every line opened, then net change and the cash balances", async () => {
        const ws = await readBack(await build(), title);
        expect(column(ws, 5, 11)).toEqual([
            "Operating activities",
            "Net income",
            "Accum Depreciation",
            "Prepaid",
            "Receivable",
            "Payables",
            "Card",
            "Payable",
            "Deferred Revenue",
            "Net cash from operating activities",
            null,
        ]);
        const labels = column(ws, 5, 40);
        expect(labels).toContain("Net change in cash");
        expect(labels.indexOf("Beginning cash")).toBeLessThan(labels.indexOf("Ending cash"));
        expect(labels).not.toContain("Effect of exchange rates on cash");
    });

    it("writes a filtered statement's own line above the net change", async () => {
        const ws = await readBack(await build({...CASH_FLOW, fromRest: CASH_FLOW.netChange}), title);
        const labels = column(ws, 5, 40);
        expect(labels.indexOf("From the rest of your books")).toBe(labels.indexOf("Net change in cash") - 1);
    });

    it("writes real numbers: the Total sums the months for flows, and takes the edge for balances", async () => {
        const ws = await readBack(await build(), title);
        const labels = column(ws, 5, 40);
        const row = (label: string) => 5 + labels.indexOf(label);
        expect(ws.getCell(row("Net change in cash"), 5).value).toBe(9500);
        expect(ws.getCell(row("Beginning cash"), 5).value).toBe(10000);
        expect(ws.getCell(row("Ending cash"), 5).value).toBe(19500);
        expect(ws.getCell(row("Net change in cash"), 5).font?.bold).toBe(true);
    });

    it("indents outline rows by level, leaves a heading's figures blank, and notes each label's full path", async () => {
        const receivable: CfLine = {
            name: "assets:receivable",
            source: "account",
            label: "Receivable",
            account: "assets:receivable",
            total: flow([-700, 0, 0]),
            rows: [
                {...cfRow("assets:receivable:clients", "Clients", flow([-700, 0, 0])), kind: "heading"},
                cfRow("assets:receivable:clients:acme", "Acme", flow([-500, 0, 0]), 1),
                cfRow("assets:receivable:clients:globex", "Globex", flow([-200, 0, 0]), 1),
            ],
        };
        const report: CashFlowStatement = {...CASH_FLOW, sections: [{...CASH_FLOW.sections[0], lines: [receivable]}]};
        const ws = await readBack(await build(report), title);
        expect(column(ws, 7, 4)).toEqual(["Receivable", "Clients", "Acme", "Globex"]);
        // Under the section (indent 1): the line, then the heading one in, its clients two in.
        expect([7, 8, 9, 10].map((row) => ws.getCell(row, 1).alignment?.indent)).toEqual([1, 2, 3, 3]);
        expect([2, 3, 4, 5].map((col) => ws.getCell(8, col).value ?? null)).toEqual([null, null, null, null]);
        expect(ws.getCell(9, 5).value).toBe(-500);
        expect(noteText(ws.getCell(7, 1).note)).toBe("assets:receivable");
        expect(noteText(ws.getCell(8, 1).note)).toBe("assets:receivable:clients");
        expect(noteText(ws.getCell(10, 1).note)).toBe("assets:receivable:clients:globex");
    });

    it("has a single Amount column on Interval = Total", async () => {
        const ws = await readBack(await build(CASH_FLOW_TOTAL), title);
        expect([2, 3].map((col) => ws.getCell(4, col).value)).toEqual(["Amount ($)", "Other commodities"]);
    });
});

describe("UNIT export/xlsx — buildSaasWorkbook", () => {
    const meta = {title: "Startup metrics", params: "2024-07-01 to 2026-06-30"};
    const column = (ws: Worksheet, from: number, count: number) => Array.from({length: count}, (_, i) => ws.getCell(from + i, 1).value);

    async function loaded(report: SaasReport): Promise<Workbook> {
        const buffer = await (await buildSaasWorkbook(report, meta)).xlsx.writeBuffer();
        const book = new Workbook();
        await book.xlsx.load(buffer as never);
        return book;
    }

    const sheet = (book: Workbook, name: string): Worksheet => {
        const ws = book.getWorksheet(name);
        if (ws === undefined) throw new Error(`worksheet "${name}" missing`);
        return ws;
    };

    /** The row whose first cell reads `label`. */
    function rowOf(ws: Worksheet, label: string): number {
        for (let row = 5; row <= ws.rowCount; row += 1) if (ws.getCell(row, 1).value === label) return row;
        throw new Error(`no row "${label}"`);
    }

    it("writes the five sheets in order when the matrix is present", async () => {
        const matrix = [{customer: "Granite Health", name: "Granite Health", segment: "mid", values: [dollars(1500), dollars(1500), dollars(1500)]}];
        const book = await loaded(startupReport({customerMatrix: matrix}));
        expect(book.worksheets.map((ws) => ws.name)).toEqual(["Metrics", "Periods", "By segment", "Customer MRR", "Definitions"]);
        const customers = sheet(book, SAAS_SHEETS.customers);
        expect([1, 2, 3, 4, 5].map((col) => customers.getCell(4, col).value)).toEqual(["Customer", "Segment", "2026-04", "2026-05", "2026-06"]);
        expect(customers.getCell(5, 1).value).toBe("Granite Health");
        expect(customers.getCell(5, 5).value).toBe(1500);
    });

    it("leaves Customer MRR out, rather than empty, without the matrix", async () => {
        const book = await loaded(startupReport());
        expect(book.worksheets.map((ws) => ws.name)).toEqual(["Metrics", "Periods", "By segment", "Definitions"]);
    });

    it("Metrics: a column per month, partial months marked, real numbers in the base", async () => {
        const report = startupReport();
        const months = [...report.months.slice(0, 2), {...report.months[2], partial: true}];
        const ws = sheet(await loaded(startupReport({months})), SAAS_SHEETS.metrics);
        expect([2, 3, 4].map((col) => ws.getCell(4, col).value)).toEqual(["2026-04", "2026-05", "2026-06 (partial)"]);
        expect(ws.getCell(rowOf(ws, "MRR"), 4).value).toBe(5850);
        // A partial month's MRR is shown, but annualising it is no run-rate.
        expect(ws.getCell(rowOf(ws, "ARR (MRR × 12)"), 3).value).toBe(70200);
        expect(ws.getCell(rowOf(ws, "ARR (MRR × 12)"), 4).value).toBeNull();
        expect(ws.getCell(rowOf(ws, "Customers"), 4).value).toBe(8);
        // June: revenue $5,950.00 (MRR + usage), COGS $1,170.00.
        expect(ws.getCell(rowOf(ws, "Gross margin %"), 4).value).toBeCloseTo((5950 - 1170) / 5950, 10);
        expect(ws.getCell(rowOf(ws, "Gross margin %"), 4).numFmt).toBe("0.0%");
        expect(ws.getCell(rowOf(ws, "Deferred revenue"), 4).value).toBe(10400);
    });

    it("Metrics: no gross margin over negative revenue, as the engine", async () => {
        const report = startupReport();
        const months = [report.months[0], report.months[1], {...report.months[2], revenue: dollars(-200)}];
        const ws = sheet(await loaded(startupReport({months})), SAAS_SHEETS.metrics);
        expect(ws.getCell(rowOf(ws, "Gross margin %"), 4).value).toBeNull();
        expect(ws.getCell(rowOf(ws, "Gross margin %"), 3).value).not.toBeNull();
    });

    it("Metrics: a household's rows are tier A only", async () => {
        const ws = sheet(await loaded(householdReport()), SAAS_SHEETS.metrics);
        const labels = column(ws, 5, 20).filter((label) => label !== null);
        expect(labels).toContain("Net burn");
        expect(labels).not.toContain("Customers");
        expect(labels).not.toContain("Gross margin %");
    });

    it("Metrics: a journal tagging only kpi: recurring exports no $0 usage or spend rows", async () => {
        const report = startupReport();
        const bare = {usage: null, sm: null, rnd: null, ga: null};
        const ws = sheet(await loaded(startupReport({current: {...report.current, ...bare}, previous: {...report.previous, ...bare}})), SAAS_SHEETS.metrics);
        const labels = column(ws, 5, 25).filter((label) => label !== null);
        expect(labels).toContain("MRR");
        for (const gone of ["Usage", "S&M", "R&D", "G&A"]) expect(labels).not.toContain(gone);
        // Either half resolving the role keeps its row.
        const withUsage = sheet(
            await loaded(startupReport({current: {...report.current, ...bare}, previous: {...report.previous, ...bare, usage: dollars(0)}})),
            SAAS_SHEETS.metrics
        );
        expect(column(withUsage, 5, 25)).toContain("Usage");
    });

    it("Metrics: marks open months apart from merely partial ones", async () => {
        const report = startupReport();
        const months = [report.months[0], {...report.months[1], partial: true}, {...report.months[2], partial: true, open: true}];
        const ws = sheet(await loaded(startupReport({months})), SAAS_SHEETS.metrics);
        expect([2, 3, 4].map((col) => ws.getCell(4, col).value)).toEqual(["2026-04", "2026-05 (partial)", "2026-06 (open)"]);
        const defs = sheet(await loaded(report), SAAS_SHEETS.definitions);
        expect(String(defs.getCell(rowOf(defs, "Metrics through"), 2).value)).toContain("(open)");
        expect(String(defs.getCell(rowOf(defs, "Burn multiple"), 2).value)).toContain("adjusted for prepayments");
    });

    it("Metrics: an adjusted-burn row when the months carry it, none when they don't", async () => {
        const ws = sheet(await loaded(startupReport()), SAAS_SHEETS.metrics);
        expect(ws.getCell(rowOf(ws, "Net burn, adjusted for prepayments"), 4).value).toBe(3720);
        const months = startupReport().months.map((m) => ({...m, netBurnAdjusted: null}));
        const bare = sheet(await loaded(startupReport({months})), SAAS_SHEETS.metrics);
        expect(column(bare, 5, 25)).not.toContain("Net burn, adjusted for prepayments");
    });

    it("Periods and Definitions: customers from billings when a half has them", async () => {
        const book = await loaded(billingReport());
        const ws = sheet(book, SAAS_SHEETS.periods);
        expect(ws.getCell(rowOf(ws, "Customers (from billings)"), 2).value).toBe(12);
        expect(ws.getCell(rowOf(ws, "Lapsed customers (from billings)"), 2).value).toBe(1);
        expect(ws.getCell(rowOf(ws, "ACV (from billings)"), 2).value).toBe(12600);
        expect(ws.getCell(rowOf(ws, "Customers (from billings)"), 3).value).toBeNull();
        const defs = sheet(book, SAAS_SHEETS.definitions);
        for (const label of ["Net burn, adjusted for prepayments", "Customers (from billings)", "ACV (from billings)", "Logo churn (from billings)"]) {
            expect(rowOf(defs, label)).toBeGreaterThan(4);
        }
    });

    it("Periods: current and previous side by side, from the fixture's figures", async () => {
        const ws = sheet(await loaded(startupReport()), SAAS_SHEETS.periods);
        expect(ws.getCell(4, 2).value).toBe("Current (2025-07-01 to 2026-06-30)");
        expect(ws.getCell(rowOf(ws, "ARR"), 2).value).toBe(70200);
        expect(ws.getCell(rowOf(ws, "ARR"), 3).value).toBe(43200);
        expect(ws.getCell(rowOf(ws, "NRR"), 2).value).toBeCloseTo(1.2083333, 6);
        expect(ws.getCell(rowOf(ws, "NRR"), 3).value).toBeNull();
        expect(ws.getCell(rowOf(ws, "Cash-out date"), 2).value).toBe("2036-03-31");
        expect(ws.getCell(rowOf(ws, "Net burn adjusted for prepayments, 3-month average"), 2).value).toBe(3693.33);
        expect(ws.getCell(rowOf(ws, "Runway basis"), 2).value).toBe("adjusted burn");
        expect(ws.getCell(rowOf(ws, "Burn multiple basis"), 2).value).toBe("adjusted burn");
        expect(ws.getCell(rowOf(ws, "Net burn, adjusted for prepayments"), 2).value).toBe(44070);
        expect(ws.getCell(rowOf(ws, "Burn multiple basis"), 3).value).toBeNull();
        // No billing-customer rows when neither half has them.
        expect(() => rowOf(ws, "Customers (from billings)")).toThrow();
    });

    it("By segment: one block per key, unassigned rows as the engine sent them", async () => {
        const ws = sheet(await loaded(startupReport()), SAAS_SHEETS.segments);
        expect(column(ws, 5, 3)).toEqual(["segment", "mid", "enterprise"]);
        expect(ws.getCell(6, 2).value).toBe(2900);
        expect(ws.getCell(6, 6).value).toBeCloseTo(1.2727, 4);
        expect(column(ws, 8, 2)).toEqual(["smb", "product"]);
    });

    it("Definitions: coverage on the customer metrics, the span on every row", async () => {
        const ws = sheet(await loaded(startupReport()), SAAS_SHEETS.definitions);
        const nrr = rowOf(ws, "NRR");
        expect(ws.getCell(nrr, 4).value).toBeCloseTo(0.9974619, 6);
        expect(ws.getCell(nrr, 5).value).toBe("2024-07-01 to 2026-06-30");
        expect(ws.getCell(rowOf(ws, "Runway"), 4).value).toBeNull();
    });
});
