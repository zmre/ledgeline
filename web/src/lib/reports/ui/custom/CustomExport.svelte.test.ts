// The Custom tab's export: a plain table unless the chart is asked for, which
// the engine remembers.

import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {downloadBlob} from "#ui/export/download.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import CustomExport from "./CustomExport.svelte";
import type {ShownReport} from "./customReport";

vi.mock("#ui/export/download.js", async (original) => ({...(await original<object>()), downloadBlob: vi.fn()}));

const shown = (over: {includeChart?: boolean; inExcel?: boolean} = {}): ShownReport => ({
    report: "Spending",
    file: "reports/spending.md",
    title: "Top payees",
    journals: null,
    notice: null,
    includeChart: over.includeChart ?? false,
    problem: null,
    block: {
        title: "Top payees",
        svg: "<svg></svg>",
        html: null,
        htmlFirst: false,
        alt: "",
        hasTable: true,
        inExcel: over.inExcel ?? true,
        warnings: [],
        notes: [],
        problem: null,
    },
});

let sent: {url: string; body: unknown}[];
let kept: string | null;

beforeEach(async () => {
    await connectFakeEngine();
    sent = [];
    kept = null;
    vi.mocked(downloadBlob).mockClear();
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input));
        sent.push({url: url.pathname + url.search, body: typeof init?.body === "string" ? JSON.parse(init.body) : null});
        if (url.pathname.endsWith("/include-chart")) return Promise.resolve(Response.json({kept}));
        return Promise.resolve(new Response("PK", {headers: {"Content-Disposition": "attachment; filename*=UTF-8''top-payees.xlsx"}}));
    });
});

afterEach(() => {
    vi.unstubAllGlobals();
});

const box = (): HTMLInputElement => screen.getByRole("checkbox", {name: "Include the chart"});
const exportIt = (): Promise<boolean> => fireEvent.click(screen.getByRole("button", {name: "Export report as xlsx"}));

describe("COMPONENT CustomExport", () => {
    it("exports the table alone until the chart is asked for, and has that remembered", async () => {
        render(CustomExport, {serverUrl: FAKE_ENGINE, shown: shown()});
        expect(box().checked).toBe(false);
        await exportIt();
        await waitFor(() => expect(downloadBlob).toHaveBeenCalledOnce());
        expect(vi.mocked(downloadBlob).mock.calls[0][0]).toBe("top-payees.xlsx");
        expect(sent.at(-1)?.url).toBe("/api/custom-report/workbook");

        await fireEvent.click(box());
        await waitFor(() => expect(sent.at(-1)).toEqual({url: "/api/custom-report/include-chart", body: {include: true}}));
        await exportIt();
        await waitFor(() => expect(sent.at(-1)?.url).toBe("/api/custom-report/workbook?chart=true"));
    });

    it("starts as it was left, and says when it can't be kept", async () => {
        render(CustomExport, {serverUrl: FAKE_ENGINE, shown: shown({includeChart: true})});
        expect(box().checked).toBe(true);
        kept = "ui-prefs.toml is a link";
        await fireEvent.click(box());
        expect((await screen.findByTestId("custom-chart-not-kept")).textContent).toContain("ui-prefs.toml is a link");
        expect(box().checked).toBe(false);
    });

    it("asks nothing where Excel has no such chart, whatever was asked before", async () => {
        render(CustomExport, {serverUrl: FAKE_ENGINE, shown: shown({includeChart: true, inExcel: false})});
        expect(screen.queryByRole("checkbox")).toBeNull();
        await exportIt();
        await waitFor(() => expect(sent.at(-1)?.url).toBe("/api/custom-report/workbook"));
    });
});
