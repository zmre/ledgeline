import {describe, expect, it} from "vitest";
import {breadcrumb, browseGroups, inFolder, shortFolder, startQuery, tabOf, tabQuery} from "./shell";
import type {ReportSummary} from "./types";

const report = (path: string, title: string): ReportSummary => ({
    path,
    title,
    url: `/${path.replace(/\.md$/, "")}/`,
    view: "document",
    folder: path.split("/").slice(0, -1).join("/"),
});

describe("tabs", () => {
    const params = (query: string) => new URLSearchParams(query);

    it("follow ?tab=, then the report or tracker named, then whether there are reports", () => {
        expect(tabOf(params("tab=metrics&report=a.md"), 3)).toBe("metrics");
        expect(tabOf(params("tab=reports"), 0)).toBe("reports");
        expect(tabOf(params("report=a.md"), 0)).toBe("reports");
        expect(tabOf(params("tracker=fitness%3Arun"), 4)).toBe("metrics");
        expect(tabOf(params(""), 2)).toBe("reports");
        expect(tabOf(params(""), 0)).toBe("metrics");
        expect(tabOf(params("tab=sideways"), 0)).toBe("metrics");
    });

    it("show Reports while the folder loads", () => {
        expect(tabOf(new URLSearchParams(""), null)).toBe("reports");
    });

    it("start on the last report, else Metrics on a phone", () => {
        expect(startQuery("a.md", true)).toEqual({tab: "reports", params: {report: "a.md"}});
        expect(startQuery("a.md", false)).toEqual({tab: "reports", params: {report: "a.md"}});
        expect(startQuery(null, true)).toEqual({tab: "metrics", params: {}});
        expect(startQuery(null, false)).toBeNull();
    });

    it("build their query", () => {
        expect(tabQuery("metrics")).toBe("?tab=metrics");
        expect(tabQuery("metrics", {tracker: "fitness:run", interval: "M"})).toBe("?tab=metrics&tracker=fitness%3Arun&interval=M");
    });
});

describe("breadcrumb", () => {
    it("has a crumb per folder and the title last", () => {
        expect(breadcrumb("health.md", "Health")).toEqual({folders: [], title: "Health"});
        expect(breadcrumb("reports/money/q4.md", "Q4")).toEqual({
            folders: [
                {label: "reports", folder: "reports"},
                {label: "money", folder: "reports/money"},
            ],
            title: "Q4",
        });
    });

    it("folds the middle of a deep path into one crumb", () => {
        const deep = breadcrumb("a/b/c/d/e/r.md", "R", 3);
        expect(deep.folders.map((c) => c.label)).toEqual(["a", "…", "d", "e"]);
        expect(deep.folders[1].folder).toBe("a/b/c");
        expect(deep.folders[3].folder).toBe("a/b/c/d/e");
    });
});

describe("browse", () => {
    const reports = [report("health.md", "Health"), report("reports/money.md", "Money"), report("reports/2026/q4/spend.md", "Q4 spending")];

    it("shortens deep folders to their last segments", () => {
        expect(shortFolder("reports")).toBe("reports");
        expect(shortFolder("reports/2026")).toBe("reports/2026");
        expect(shortFolder("reports/2026/q4")).toBe("…/2026/q4");
        expect(shortFolder("a/b/c/d", 1)).toBe("…/d");
    });

    it("knows what is in a folder", () => {
        expect(inFolder("reports/money.md", "")).toBe(true);
        expect(inFolder("reports/money.md", "reports")).toBe(true);
        expect(inFolder("reportsx/money.md", "reports")).toBe(false);
    });

    it("filters by every word of the query, in title or path, within a folder", () => {
        expect(browseGroups(reports, "").flatMap((g) => g.reports.map((r) => r.title))).toEqual(["Health", "Money", "Q4 spending"]);
        expect(browseGroups(reports, "SPEND q4").flatMap((g) => g.reports.map((r) => r.path))).toEqual(["reports/2026/q4/spend.md"]);
        expect(browseGroups(reports, "2026").map((g) => g.folder)).toEqual(["reports/2026/q4"]);
        expect(browseGroups(reports, "", "reports").flatMap((g) => g.reports.map((r) => r.title))).toEqual(["Money", "Q4 spending"]);
        expect(browseGroups(reports, "health", "reports")).toEqual([]);
    });
});
