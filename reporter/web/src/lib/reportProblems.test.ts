import {describe, expect, it} from "vitest";
import {folderProblems, hasNoJournal, oneLine, reportProblems} from "./reportProblems";
import type {ReportDetail} from "./types";

const detail = (over: Partial<ReportDetail> = {}): ReportDetail => ({
    path: "reports/health.md",
    title: "Health",
    url: "/reports/health/",
    view: "document",
    defaultView: "document",
    journals: [],
    outside: [],
    blocks: [],
    warnings: [],
    problems: [],
    ...over,
});

const NO_JOURNAL =
    "no journal for this report: the folder has 3 standalone journals (a.journal, b/c.journal, d.journal); choose one with `journal:` in the frontmatter, or set `[reporter] journal` in ledgeline.toml";

describe("report problems", () => {
    it("cuts a title to one line", () => {
        expect(oneLine("one\ntwo")).toBe("one");
        expect(oneLine("x".repeat(200), 10)).toBe(`${"x".repeat(9)}…`);
    });

    it("say a missing journal in one line, keep the list as detail, and offer the fix", () => {
        const fix = {label: "Choose…", run: () => {}};
        const [problem] = reportProblems(detail({problems: [NO_JOURNAL]}), fix);
        expect(problem.title).toBe("Health has no journal");
        expect(problem.title).not.toContain("a.journal");
        expect(problem.detail).toBe(NO_JOURNAL);
        expect(problem.severity).toBe("error");
        expect(problem.fix).toBe(fix);
        expect(problem.path).toBe("reports/health.md");
        expect(hasNoJournal(detail({problems: [NO_JOURNAL]}))).toBe(true);
        expect(hasNoJournal(detail({problems: [NO_JOURNAL], journals: ["main.journal"]}))).toBe(false);
        expect(hasNoJournal(null)).toBe(false);
    });

    it("list other problems as errors and warnings as warnings", () => {
        const list = reportProblems(
            detail({journals: ["main.journal"], problems: ["main.journal: parse error\nline 3"], warnings: ["b1: specify a commodity"]})
        );
        expect(list.map((p) => [p.severity, p.title])).toEqual([
            ["error", "main.journal: parse error"],
            ["warning", "b1: specify a commodity"],
        ]);
        expect(list[0].detail).toBe("main.journal: parse error\nline 3");
        expect(list[1].detail).toBeUndefined();
        expect(new Set(list.map((p) => p.id)).size).toBe(2);
        expect(reportProblems(null)).toEqual([]);
    });

    it("list the folder's problems as warnings", () => {
        expect(folderProblems(["reports/x.md: not readable"])).toEqual([
            {id: "folder-0", severity: "warning", title: "reports/x.md: not readable", detail: undefined},
        ]);
    });
});

describe("choose journals", () => {
    it("falls back to Edit source until a choose action is registered", async () => {
        const {chooseJournalsAction} = await import("./reportProblems");
        const {isActionId} = await import("./keys/actions");
        const id = chooseJournalsAction();
        expect(isActionId(id)).toBe(true);
    });
});
