import {describe, expect, it} from "vitest";
import {composeBody, displayText, joinTerms, optionText, optionValue, quoteValue, setOption, splitTerms} from "./body";

describe("block bodies", () => {
    it("quotes only what the grammar would misread", () => {
        expect(quoteValue("60")).toBe("60");
        expect(quoteValue("Miles this month")).toBe('"Miles this month"');
        expect(quoteValue('say "hi"')).toBe('"say \\"hi\\""');
        expect(quoteValue("#1")).toBe('"#1"');
        expect(quoteValue("")).toBe('""');
        expect(optionText("donut", "yes")).toBe("donut");
        expect(optionText("goal", "60")).toBe("goal=60");
    });

    it("writes displays under the source", () => {
        expect(composeBody("bal x -M", [])).toBe("bal x -M\n");
        expect(
            composeBody(" bal x ", [
                {type: "Pie", options: [{key: "donut", value: "yes"}]},
                {
                    type: "Value",
                    options: [
                        {key: "title", value: "A b"},
                        {key: "goal", value: ""},
                    ],
                },
            ])
        ).toBe('bal x\n\nPie\n  donut\n\nValue\n  title="A b"\n');
        expect(displayText({type: "Bar", options: []})).toBe("Bar");
    });

    it("sets and reads options", () => {
        let d = {type: "Bar", options: [{key: "stacked", value: "yes"}]};
        d = setOption(d, "goal-line", "40");
        expect(optionValue(d, "goal-line")).toBe("40");
        d = setOption(d, "stacked", "");
        expect(d.options).toEqual([{key: "goal-line", value: "40"}]);
        expect(optionValue(d, "nope")).toBe("");
    });

    it("splits list fields", () => {
        expect(splitTerms('expenses, income "a b"')).toEqual(["expenses", "income", "a b"]);
        expect(joinTerms(["expenses", "a b"])).toBe('expenses "a b"');
    });
});
