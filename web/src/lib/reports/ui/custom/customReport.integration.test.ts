// INTEGRATION: Reports > Custom against a live engine (`just
// test-integration`): fixtures/custom-report's reports, found beside
// sample.journal, through the SPA's own decoders. That engine is the headless
// `--server`, so there is no file picker and Reporter can't be opened. It runs
// with LEDGELINE_UI_PREFS_IN_BROWSER, so the choice is kept in its memory and
// no settings file is written.

import {describe, expect, it} from "vitest";
import {LedgelineApi, NativeApiUnavailableError} from "#lib/api/native.js";
import {customWorkbook, decodeChosen, decodeCustomReport, decodeReportBlock, decodeReportBlocks, decodeReportList} from "./customReport";

const apiUrl = process.env.LEDGELINE_API_URL;

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live custom report", () => {
    const api = (): LedgelineApi => new LedgelineApi(apiUrl ?? "");

    async function spending(): Promise<string> {
        const {reports} = decodeReportList(await api().customReports());
        const found = reports.find((report) => report.file.endsWith("custom-report/reports/spending.md"));
        expect(found?.title).toBe("Spending");
        return found?.id ?? "";
    }

    it("lists reports, previews a block, and shows the one chosen", async () => {
        const report = await spending();
        const {blocks} = decodeReportBlocks(await api().customReportBlocks(report));
        expect(blocks.map((block) => block.title)).toContain("Last quarter");
        const preview = decodeReportBlock(await api().previewCustomReport(report, 0, 640));
        expect(preview.svg).toContain('width="640"');
        const quarter = blocks.find((block) => block.title === "Last quarter")?.index ?? -1;
        expect(decodeChosen(await api().chooseCustomReport(report, quarter))).toBeNull();

        const answer = decodeCustomReport(await api().customReport(640));
        expect(answer).toMatchObject({canBrowse: false, canOpen: false});
        expect(answer.shown).toMatchObject({report: "Spending", title: "Last quarter", problem: null});
        // sample.journal is open; the report reads its own books.
        expect(answer.shown?.journals?.[0]).toContain("custom-report/books.journal");
        const workbook = answer.shown === null ? null : customWorkbook(answer.shown, new Date());
        expect(workbook?.sheets[0].rows.at(-1)?.strong).toBe(true);
    });

    it("refuses a file by name, and has no desktop to browse or open with", async () => {
        await expect(api().customReportBlocks("custom-report/reports/spending.md")).rejects.toThrow("isn't in the list");
        await expect(api().browseCustomReport()).rejects.toBeInstanceOf(NativeApiUnavailableError);
        await expect(api().openInReporter()).rejects.toBeInstanceOf(NativeApiUnavailableError);
    });
});
