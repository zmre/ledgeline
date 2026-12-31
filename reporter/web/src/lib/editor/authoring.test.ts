import {describe, expect, it} from "vitest";
import {defaultFolder, fileNameFor, filterJournals, initialTicks, joinPath, matching, shortFolder, splitPath, toggleTick, withMd} from "./authoring";

describe("report authoring helpers", () => {
    it("derive a file name from the title, as the server would", () => {
        expect(fileNameFor("Weekly numbers")).toBe("weekly-numbers.md");
        expect(fileNameFor("Money: 2026 / Q1")).toBe("money-2026-q1.md");
        expect(fileNameFor("!!")).toBe("report.md");
        expect(fileNameFor("Café crème")).toBe("café-crème.md");
        expect(fileNameFor("x".repeat(80))).toBe(`${"x".repeat(60)}.md`);
        expect(withMd("q4")).toBe("q4.md");
        expect(withMd("Q4.MD")).toBe("Q4.MD");
    });

    it("filter, tick and order the journal checklist", () => {
        const offered = ["all.journal", "fixtures/books/main.journal", "git.journal"];
        expect(filterJournals(offered, "BOOKS main")).toEqual(["fixtures/books/main.journal"]);
        expect(filterJournals(offered, "")).toEqual(offered);
        expect(initialTicks(offered, ["git.journal", "gone.journal"])).toEqual(["git.journal"]);
        expect(toggleTick(offered, ["git.journal"], "all.journal")).toEqual(["all.journal", "git.journal"]);
        expect(toggleTick(offered, ["all.journal", "git.journal"], "all.journal")).toEqual(["git.journal"]);
    });

    it("filter the Add block dialog's trackers by account or kind", () => {
        const trackers = [
            {account: "github:me:repo:stars", kind: "level"},
            {account: "fitness:run", kind: "sum"},
            {account: "habits:read", kind: "check"},
        ];
        const find = (query: string): typeof trackers => matching(trackers, query, (t) => `${t.account} ${t.kind}`);
        expect(find("stars").map((t) => t.account)).toEqual(["github:me:repo:stars"]);
        expect(find("CHECK").map((t) => t.account)).toEqual(["habits:read"]);
        expect(find("")).toHaveLength(3);
    });

    it("put a new report beside the current one, else in reports/", () => {
        expect(defaultFolder("q4", ["", "q4", "reports"])).toBe("q4");
        expect(defaultFolder(null, ["", "reports"])).toBe("reports");
        expect(defaultFolder(null, [""])).toBe("");
        expect(defaultFolder("", ["", "reports"]), "a report at the top: its sibling goes there too").toBe("");
    });

    it("join and split report paths and shorten long folders", () => {
        expect(joinPath("reports/", "x")).toBe("reports/x.md");
        expect(joinPath("", "x.md")).toBe("x.md");
        expect(splitPath("a/b/c.md")).toEqual({folder: "a/b", name: "c.md"});
        expect(splitPath("c.md")).toEqual({folder: "", name: "c.md"});
        expect(shortFolder("a/b/c/d")).toBe("…/c/d");
        expect(shortFolder("a/b")).toBe("a/b");
        expect(shortFolder("")).toBe("(top of the folder)");
    });
});
