import {describe, expect, it} from "vitest";
import {lineKinds} from "./codeView";

describe("report source colouring", () => {
    it("marks frontmatter, fences, block lines, rules and markers", () => {
        const text = [
            "---",
            "type: report",
            "---",
            "# Title",
            "```ledgeline-report",
            "bal x",
            "```",
            "<!-- ledgeline-report:begin lr-1 -->",
            "--- {area=a}",
            "prose",
        ].join("\n");
        expect(lineKinds(text)).toEqual(["frontmatter", "frontmatter", "frontmatter", "heading", "fence", "block", "fence", "marker", "rule", null]);
    });
});
