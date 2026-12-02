// INTEGRATION: the journal detail layout wire (plan 52 D9) against a live
// engine (`just test-integration`, serving fixtures/sample.journal; every live
// suite pins today to 2026-07-08). Skipped unless LEDGELINE_API_URL is set.
//
// Pins the CONTRACT `/api/journal/layout` makes to the SPA, decoded through the
// SPA's own client and decoders: for any filter its runs describe exactly the
// rows `/api/journal/rows` serves — same generation, same total, and per row
// the same `compact` flag and a line count matching the row's postings (2 for
// a collapsed transfer, 0 for a recognition group row). The auto rule itself
// is pinned in Rust (`view::legs`).

import {describe, expect, it} from "vitest";
import {decodeJournalLayout, decodeRowsPage, decodeJournalSummary} from "#lib/api/journalViewDecode.js";
import {LedgelineApi, type JournalQueryFilter} from "#lib/api/native.js";
import type {JournalLayout, JournalRow} from "#lib/journalView/types.js";

const apiUrl = process.env.LEDGELINE_API_URL;
const TODAY = "2026-07-08";
const ALL: JournalQueryFilter = {from: null, to: null, accounts: new Set<string>(), query: ""};

/** The `[lines, compact]` a served row should have. */
function shapeOf(row: JournalRow): [number, boolean] {
    const lines =
        row.recognitionGroup !== undefined
            ? 0
            : row.transfer !== undefined
              ? 2
              : row.txn.postings.reduce((sum, posting) => sum + Math.max(1, posting.amounts.length), 0);
    return [lines, row.compact === true];
}

/** The runs expanded to one `[lines, compact]` per row. */
function decoded(layout: JournalLayout): [number, boolean][] {
    return layout.runs.flatMap(([lines, compact, count]) => Array.from({length: count}, (): [number, boolean] => [lines, compact]));
}

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live journal layout", () => {
    const api = (): LedgelineApi => new LedgelineApi(apiUrl ?? "");

    async function allRows(filter: JournalQueryFilter): Promise<{generation: string; total: number; rows: JournalRow[]}> {
        const rows: JournalRow[] = [];
        for (let offset = 0; ; offset += 1000) {
            const page = decodeRowsPage(await api().journalRows(filter, {offset, limit: 1000, today: TODAY}));
            rows.push(...page.rows);
            if (page.rows.length < 1000 || rows.length >= page.total) return {generation: page.generation, total: page.total, rows};
        }
    }

    for (const [name, filter] of [
        ["the whole journal", ALL],
        ["an account filter", {...ALL, accounts: new Set(["expenses:food"])}],
        ["a date range and search", {...ALL, from: "2026-01-01", query: "a"}],
    ] as const) {
        it(`describes the rows /rows serves for ${name}`, async () => {
            const layout = decodeJournalLayout(await api().journalLayout(filter));
            const served = await allRows(filter);
            expect(layout.generation).toBe(served.generation);
            expect(layout.total).toBe(served.total);
            expect(decoded(layout)).toEqual(served.rows.map(shapeOf));
        });
    }

    it("agrees with the summary's total and has both compact and expanded rows", async () => {
        const layout = decodeJournalLayout(await api().journalLayout(ALL));
        const summary = decodeJournalSummary(await api().journalSummary(ALL));
        expect(layout.total).toBe(summary.total);
        const flags = new Set(decoded(layout).map(([, compact]) => compact));
        expect(flags).toEqual(new Set([true, false]));
    });
});
