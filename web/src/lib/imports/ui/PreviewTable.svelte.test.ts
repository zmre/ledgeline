// The converted-file panel's notes. What matters here: Apple receipts left out
// of an email upload are named on the screen as a warning beside the preview,
// while other email in the mailbox is only an aside — and neither stops the
// rows that were read from being shown.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {decodeStagedFile} from "#lib/api/nativeDecode.js";
import PreviewTable from "./PreviewTable.svelte";

const RECEIPTS_STAGE = {
    stageId: "opaque-token",
    format: "csv",
    preview: {header: ["date", "order_id", "amount"], rows: [["2026-10-16", "MZZ0000001", "15.77"]], rowCount: 1, truncated: false},
    statement: null,
    notes: [] as unknown[],
    candidates: [],
    defaults: {csvPath: "apple-receipts.csv", uploadCsvPath: "apple-receipts.csv", journalId: "main.journal"},
};

function renderWith(note: unknown) {
    render(PreviewTable, {staged: decodeStagedFile({...RECEIPTS_STAGE, notes: [note]})});
}

describe("COMPONENT PreviewTable", () => {
    it("warns about each skipped receipt and still shows the rows that were read", () => {
        renderWith({
            kind: "receiptsSkipped",
            receipts: [{label: "2026-10-17 MZZ0000002", reason: "subtotal 9.99 + tax 0.52 is not the total 11.00"}],
            more: 0,
            notReceipts: 1,
        });

        const alert = screen.getByRole("alert");
        expect(alert.textContent).toContain("Skipped 1 Apple receipt that couldn't be read");
        expect(alert.textContent).toContain("2026-10-17 MZZ0000002 (subtotal 9.99 + tax 0.52 is not the total 11.00)");
        expect(alert.textContent).toContain("Skipped 1 email that isn't an Apple receipt.");
        expect(screen.getByText("MZZ0000001")).toBeTruthy();
    });

    it("mentions other email quietly, without an alert", () => {
        renderWith({kind: "receiptsSkipped", receipts: [], more: 0, notReceipts: 3});

        expect(screen.queryByRole("alert")).toBeNull();
        expect(screen.getByText("Skipped 3 emails that aren't Apple receipts.")).toBeTruthy();
    });
});
