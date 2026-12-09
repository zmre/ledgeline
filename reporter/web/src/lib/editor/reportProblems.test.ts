import {describe, expect, it, vi} from "vitest";
import type {ReportDetail} from "../types";
import {reportProblems} from "./reportProblems";

const detail = (over: Partial<ReportDetail> = {}): ReportDetail => ({
    path: "reports/r.md",
    title: "R",
    url: "/reports/r/",
    view: "document",
    defaultView: "document",
    journals: [],
    outside: [],
    blocks: [],
    warnings: [],
    problems: [],
    ...over,
});

describe("a report's problems", () => {
    it("are nothing for a healthy report", () => {
        expect(reportProblems(detail(), {chooseJournals: vi.fn(), makeRelative: vi.fn()})).toEqual([]);
    });

    it("say once that there is no journal, with a chooser (D8)", () => {
        const choose = vi.fn();
        const [only, ...rest] = reportProblems(detail({noJournal: true}), {chooseJournals: choose, makeRelative: vi.fn()});
        expect(rest).toEqual([]);
        expect(only.title).toBe("This report has no journal");
        expect(only.fix?.label).toBe("Choose…");
        void only.fix?.run();
        expect(choose).toHaveBeenCalledOnce();
    });

    it("offer to make a root-based journal relative", () => {
        const relative = vi.fn();
        const [only] = reportProblems(detail({rootJournals: ["/main.journal"]}), {chooseJournals: vi.fn(), makeRelative: relative});
        expect(only.title).toContain("/main.journal");
        expect(only.fix?.label).toBe("Make relative");
        void only.fix?.run();
        expect(relative).toHaveBeenCalledOnce();
    });

    it("list the server's other problems as errors", () => {
        const items = reportProblems(detail({problems: ["journal `x`: it was not found"]}), {chooseJournals: vi.fn(), makeRelative: vi.fn()});
        expect(items).toEqual([expect.objectContaining({severity: "error", title: "journal `x`: it was not found"})]);
    });
});
