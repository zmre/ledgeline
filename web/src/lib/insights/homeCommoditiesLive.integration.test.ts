// INTEGRATION: Home's Commodities choice against a live engine
// (`just test-integration`, serving fixtures/sample.journal; every live suite
// pins today to 2026-07-08). Skipped unless LEDGELINE_API_URL is set.
//
// Pins the CONTRACT the Home routes make to the SPA, decoded through the SPA's
// own client and decoders: as recorded they offer the choice and convert
// nothing; under Show in $ the summary, the chart and the Balances view come
// back in $. sample.journal spends in $ and EUR, so it offers the choice. The
// conversion itself is pinned in Rust (`home_conversions.rs`,
// `journal_view_endpoints.rs`).

import {describe, expect, it} from "vitest";
import {decodeCashBalances, decodeChart, decodeJournalSummary} from "#lib/api/journalViewDecode.js";
import {LedgelineApi, type JournalQueryFilter} from "#lib/api/native.js";
import {toNumber} from "#lib/domain/money.js";

const apiUrl = process.env.LEDGELINE_API_URL;
const TODAY = "2026-07-08";
const ALL: JournalQueryFilter = {from: null, to: null, accounts: new Set<string>(), query: ""};
const IN_DOLLARS = {valueIn: "$"};

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live Home commodities", () => {
    const api = (): LedgelineApi => new LedgelineApi(apiUrl ?? "");

    it("as recorded, offers Show in $ and keeps the euros as euros", async () => {
        const summary = decodeJournalSummary(await api().journalSummary(ALL));
        expect(summary.commodityOptions?.present).toEqual(expect.arrayContaining(["$", "EUR"]));
        expect(summary.commodityOptions?.showIn).toContain("$");
        expect(summary.commodities).toContain("EUR");
    });

    // hledger -f fixtures/sample.journal bal type:X --value=then,$ --infer-market-prices
    //   → $100,037.17 (as recorded: $98,992.11 and 933,25 EUR)
    it("in $, values every posting at its date, as hledger does", async () => {
        const summary = decodeJournalSummary(await api().journalSummary(ALL, undefined, null, IN_DOLLARS));
        expect(summary.perCommodity[0]?.commodity).toBe("$");
        expect(summary.commodities).not.toContain("EUR");
        expect(toNumber(summary.perCommodity[0]?.expenses ?? {m: 0n, p: 0})).toBeCloseTo(100_037.17, 2);
        expect(summary.meta?.unpriced).toEqual([]);
    });

    it("in $, the chart says how it valued", async () => {
        const chart = decodeChart(await api().journalChart(ALL, {mode: "pie", commodity: "$", depth: 2, category: "expense", max: 8}, IN_DOLLARS));
        expect(chart.commodity).toBe("$");
        expect(chart.meta?.unpriced).toEqual([]);
        expect(chart.pie?.length ?? 0).toBeGreaterThan(0);
    });

    it("in $, the Balances view holds nothing but dollars", async () => {
        const recorded = decodeCashBalances(await api().cashBalances(TODAY));
        expect(recorded.commodities).toContain("EUR");
        const view = decodeCashBalances(await api().cashBalances(TODAY, IN_DOLLARS));
        expect(view.commodities).toEqual(["$"]);
        expect(view.commodityOptions?.present).toContain("EUR");
        expect(view.meta?.unpriced).toEqual([]);
    });
});
