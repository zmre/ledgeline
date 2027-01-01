import {describe, expect, it} from "vitest";
import {filteredNames} from "./filtered";

describe("UNIT filteredNames", () => {
    const names = {title: "Balance Sheet", params: "as of 2026-12-30", filename: "balance-sheet-2026-12-30.xlsx"};

    it("changes nothing without a filter", () => {
        expect(filteredNames(names, undefined)).toBe(names);
    });

    it("says it in the title, the line under it and the file's name", () => {
        expect(filteredNames(names, ":js")).toEqual({
            title: "Balance Sheet (filtered)",
            params: "Only: :js · as of 2026-12-30",
            filename: "balance-sheet-filtered-2026-12-30.xlsx",
        });
    });

    it.each([
        ["income-statement-2026-01-01-to-2026-12-31-monthly.xlsx", "income-statement-filtered-2026-01-01-to-2026-12-31-monthly.xlsx"],
        ["report.xlsx", "report-filtered.xlsx"],
    ])("names %s once", (filename, filtered) => {
        expect(filteredNames({...names, filename}, ":js").filename).toBe(filtered);
    });
});
