import {describe, expect, it} from "vitest";
import {folderProblems, hasNoJournal, oneLine} from "./reportProblems";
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

describe("report problems", () => {
    it("cuts a title to one line", () => {
        expect(oneLine("one\ntwo")).toBe("one");
        expect(oneLine("x".repeat(200), 10)).toBe(`${"x".repeat(9)}…`);
    });

    it("read the no-journal state from the server's flag", () => {
        expect(hasNoJournal(detail({noJournal: true}))).toBe(true);
        expect(hasNoJournal(detail({journals: ["main.journal"]}))).toBe(false);
        expect(hasNoJournal(null)).toBe(false);
    });

    it("list the folder's problems as warnings", () => {
        expect(folderProblems(["reports/x.md: not readable"])).toEqual([
            {id: "folder-0", severity: "warning", title: "reports/x.md: not readable", detail: undefined},
        ]);
    });
});

describe("choose journals", () => {
    it("falls back to Edit markdown until a choose action is registered", async () => {
        const {chooseJournalsAction} = await import("./reportProblems");
        const {isActionId} = await import("./keys/actions");
        const id = chooseJournalsAction();
        expect(isActionId(id)).toBe(true);
    });
});
