// INTEGRATION: the workbook of a report opened with nothing chosen, against a
// live engine (`just test-integration`, serving fixtures/sample.journal).
// Skipped unless LEDGELINE_API_URL is set.
//
// Such a report comes in the books' main money, which the engine picks. Its
// workbook must be the one that choosing that money makes, cell for cell, and
// hold only figures that are on the screen, in that money alone.

import type {Workbook} from "exceljs";
import {describe, expect, it} from "vitest";
import {toNumber, type Dec} from "#lib/domain/money.js";
import {defaultReportParams, TAB_DEFAULTS, type CommodityTab, type ReportParams} from "#lib/reports/ui/params.js";
import {buildReportQuery, reports, type AnyReport} from "#lib/stores/reports.svelte.js";
import {
    buildAccountReportWorkbook,
    buildBalanceSheetWorkbook,
    buildCashFlowWorkbook,
    buildIncomeStatementWorkbook,
    buildWorkbook,
    type WorkbookMeta,
} from "./xlsx";

const apiUrl = process.env.LEDGELINE_API_URL;
const META: WorkbookMeta = {title: "Report", params: "opened"};
const WINDOW = {asOf: "2026-06-30", bsFrom: "2026-01-01", from: "2026-01-01", to: "2026-06-30", cfFrom: "2026-01-01", cfTo: "2026-06-30"};

type Tab = Exclude<CommodityTab, "insights" | "subs" | "nw">;
const VIEWS: [string, Tab, Partial<ReportParams>][] = [
    ["Balance Sheet", "bs", {}],
    ["Balance Sheet by month", "bs", {interval: "monthly"}],
    ["P&L", "is", {}],
    ["P&L by month", "is", {interval: "monthly"}],
    ["Cash Flow", "cf", {}],
    ["Accounts", "accounts", {}],
];

async function opened(params: ReportParams): Promise<AnyReport & {mainMoney?: string | null}> {
    await reports.load(apiUrl ?? "", buildReportQuery(params));
    expect(reports.error).toBeNull();
    const {report} = reports;
    if (report === null) throw new Error("no report");
    return report;
}

function workbook(report: AnyReport): Promise<Workbook> {
    if (!("kind" in report)) return buildWorkbook(report, META);
    switch (report.kind) {
        case "balanceSheet":
        case "balanceSheetColumns":
            return buildBalanceSheetWorkbook(report, META);
        case "incomeStatement":
            return buildIncomeStatementWorkbook(report, META);
        case "cashFlow":
            return buildCashFlowWorkbook(report, META, report.base ?? null);
        case "accounts":
            return buildAccountReportWorkbook(report, META);
    }
}

interface Written {
    at: string;
    value: unknown;
    format: string;
}

function cells(book: Workbook): Written[] {
    const out: Written[] = [];
    for (const sheet of book.worksheets)
        sheet.eachRow((row) => {
            row.eachCell((cell) => {
                out.push({at: `${sheet.name}!${cell.address}`, value: cell.value, format: cell.numFmt});
            });
        });
    return out;
}

/** Every amount in `value`, wherever it is, by commodity. */
function amounts(value: unknown, found: Map<string, Set<number>> = new Map()): Map<string, Set<number>> {
    if (value instanceof Map) {
        for (const [commodity, money] of value as Map<string, Dec>) {
            const set = found.get(commodity) ?? new Set();
            set.add(Math.abs(toNumber(money)));
            found.set(commodity, set);
        }
    } else if (typeof value === "object" && value !== null) for (const part of Object.values(value)) amounts(part, found);
    return found;
}

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live workbook of a report nobody chose the money of", () => {
    it.each(VIEWS)("%s: the money and the figures on the screen", async (_name, tab, controls) => {
        const {interval, count} = TAB_DEFAULTS[tab];
        const params: ReportParams = {...defaultReportParams(), tab, interval, count, ...WINDOW, ...controls};
        expect(params.commodities[tab]).toBeNull();
        const screen = await opened(params);
        expect(screen.mainMoney).toBe("$");
        const written = cells(await workbook(screen));

        const chosen = await opened({...params, commodities: {...params.commodities, [tab]: {showIn: "$", atCost: false, except: []}}});
        expect(written).toEqual(cells(await workbook(chosen)));

        // Half a cent and a little: the workbook rounds as the screen does. An empty amount is 0.
        const shown = [0, ...(amounts(screen).get("$") ?? [])];
        const figures = written.filter((cell) => typeof cell.value === "number" && !cell.format.includes("%"));
        expect(figures.length).toBeGreaterThan(5);
        for (const {at, value, format} of figures) {
            if (value !== 0) expect(format, at).toContain("$");
            expect(
                shown.some((amount) => Math.abs(amount - Math.abs(value as number)) < 0.00501),
                `${at}: ${String(value)}`
            ).toBe(true);
        }
    });
});
