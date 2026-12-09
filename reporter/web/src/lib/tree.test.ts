import {describe, expect, it} from "vitest";
import {groupByFolder, neighbour} from "./tree";
import type {ReportSummary} from "./types";

const r = (path: string, folder: string): ReportSummary => ({path, folder, title: path, url: `/${path}/`, view: "document"});
const reports = [r("z/b.md", "z"), r("a.md", ""), r("m/c.md", "m")];

describe("tree", () => {
    it("groups root first, then folders by name", () => {
        expect(groupByFolder(reports).map((g) => g.folder)).toEqual(["", "m", "z"]);
    });
    it("walks neighbours in tree order", () => {
        expect(neighbour(reports, "a.md", 1)?.path).toBe("m/c.md");
        expect(neighbour(reports, "z/b.md", 1)).toBeNull();
        expect(neighbour(reports, null, -1)?.path).toBe("z/b.md");
    });
});
