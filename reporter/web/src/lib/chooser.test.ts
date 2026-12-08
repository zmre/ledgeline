import {describe, expect, it} from "vitest";
import {addRecent, backspace, emptyList, folderOf, hitRows, moveSelection, needsSearch, searchQuery} from "./chooser";
import type {ReportSummary} from "./types";

const report = (path: string, title: string): ReportSummary => {
    const at = path.lastIndexOf("/");
    return {path, title, url: `/${path.replace(/\.md$/, "")}/`, view: "document", folder: at < 0 ? "" : path.slice(0, at)};
};
const reports = [report("a.md", "A"), report("reports/health.md", "Health"), report("reports/money.md", "Money")];

describe("chooser", () => {
    it("prefixes the locked chip", () => {
        expect(searchQuery({chip: true, query: " runs ", folderOnly: false})).toBe("type:report runs");
        expect(searchQuery({chip: false, query: "runs", folderOnly: false})).toBe("runs");
        expect(needsSearch({chip: true, query: "", folderOnly: false})).toBe(false);
        expect(needsSearch({chip: false, query: "", folderOnly: false})).toBe(true);
    });

    it("removes the chip on backspace in an empty query only", () => {
        expect(backspace({chip: true, query: "", folderOnly: false}).chip).toBe(false);
        expect(backspace({chip: true, query: "x", folderOnly: false}).chip).toBe(true);
    });

    it("lists recents first, then the tree, each once", () => {
        const rows = emptyList(reports, ["reports/money.md", "gone.md"]);
        expect(rows.map((r) => r.path)).toEqual(["reports/money.md", "a.md", "reports/health.md"]);
        expect(emptyList(reports, [], folderOf("reports/x.md")).map((r) => r.path)).toEqual(["reports/health.md", "reports/money.md"]);
    });

    it("names hits by the folder's reports", () => {
        const rows = hitRows(
            [
                {url_path: "/reports/health/", title: null, snippet: null, score: 1},
                {url_path: "/notes/x/", title: "X", snippet: "s", score: 1},
            ],
            reports
        );
        expect(rows[0]).toMatchObject({title: "Health", path: "reports/health.md"});
        expect(rows[1]).toMatchObject({title: "X", path: null, detail: "s"});
    });

    it("wraps the selection and keeps recents unique", () => {
        expect(moveSelection(0, -1, 3)).toBe(2);
        expect(moveSelection(2, 1, 3)).toBe(0);
        expect(moveSelection(0, 1, 0)).toBe(0);
        expect(addRecent(["a", "b"], "b")).toEqual(["b", "a"]);
        expect(folderOf("a.md")).toBeUndefined();
    });
});
