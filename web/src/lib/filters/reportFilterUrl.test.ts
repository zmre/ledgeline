import {describe, expect, it} from "vitest";
import {filterInSearch, searchWithFilter} from "./reportFilterUrl";

describe("UNIT reportFilterUrl", () => {
    it("leaves a query string without a filter exactly as it is", () => {
        expect(searchWithFilter("tab=bs", "")).toBe("tab=bs");
        expect(searchWithFilter("", "")).toBe("");
    });

    it.each([":js", "payee:'a|b' not:js", "tag:class=rental&x", "100%"])("round-trips %s beside the page's own", (filter) => {
        const search = searchWithFilter("tab=bs&asof=2026-12-30", filter);
        expect(search.startsWith("tab=bs&asof=2026-12-30&q=")).toBe(true);
        expect(filterInSearch(`?${search}`)).toBe(filter);
        expect(filterInSearch(searchWithFilter("", filter))).toBe(filter);
    });

    it("reads a missing or blank one as none", () => {
        expect([filterInSearch(""), filterInSearch("?q=%20"), filterInSearch("?tab=bs")]).toEqual(["", "", ""]);
    });
});
