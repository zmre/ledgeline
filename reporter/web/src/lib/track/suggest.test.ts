import {describe, expect, it} from "vitest";
import {asOptions, matchAccountOptions} from "#ui/ui/comboMatch.js";
import {commoditiesOf, matchCommodityOptions} from "./suggest.js";

const values = (options: {value: string}[]): string[] => options.map((o) => o.value);

describe("Track's suggestions", () => {
    it("stay short however many accounts there are", () => {
        const many = asOptions(Array.from({length: 5000}, (_, i) => `expenses:shop ${i}`));
        expect(matchAccountOptions("", many)).toHaveLength(50);
        expect(matchAccountOptions("exp:shop", many)).toHaveLength(50);
        expect(matchCommodityOptions("", many)).toHaveLength(50);
    });

    it("match accounts by their parts", () => {
        const accounts = asOptions(["assets:cash", "expenses:food:groceries"]);
        expect(values(matchAccountOptions("exp:groc", accounts))).toEqual(["expenses:food:groceries"]);
    });

    it("put the commodities that start with the text first, in the books' order", () => {
        expect(values(matchCommodityOptions("m", asOptions(["km", "min", "mi", "$"])))).toEqual(["min", "mi", "km"]);
        expect(values(matchCommodityOptions("", asOptions(["km", "$"])))).toEqual(["km", "$"]);
    });

    it("offer the journal's own commodities, or every journal's once", () => {
        const data = {
            templates: [],
            accounts: [],
            warnings: [],
            commodities: [
                {journal: "a.journal", names: ["$", "h"]},
                {journal: "b.journal", names: ["h", "mi"]},
            ],
        };
        expect(commoditiesOf(data, "b.journal")).toEqual(["h", "mi"]);
        expect(commoditiesOf(data, "")).toEqual(["$", "h", "mi"]);
        expect(commoditiesOf(null, "")).toEqual([]);
    });
});
