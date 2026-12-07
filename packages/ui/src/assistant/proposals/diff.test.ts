// A proposal's unified diff, classified for colouring (plan 49 §7.3).

import {describe, expect, it} from "vitest";
import {diffLines, diffStats} from "./diff";
import {DIFF} from "./fixtures";

describe("UNIT diffLines", () => {
    it("classifies headers, hunks, additions, removals and context", () => {
        expect(diffLines(DIFF).map((l) => l.kind)).toEqual(["meta", "meta", "hunk", "context", "del", "add", "add", "context"]);
        expect(diffStats(diffLines(DIFF))).toEqual({added: 2, removed: 1});
    });

    it("reads a removed line that starts with -- as a removal inside a hunk", () => {
        expect(diffLines("@@ -1 +1 @@\n--- a comment line\n+++ another").map((l) => l.kind)).toEqual(["hunk", "del", "add"]);
    });

    it("keeps hostile lines as text, exactly", () => {
        const lines = diffLines("@@ -0,0 +1 @@\n+<img src=x onerror=alert(1)>\n\\ No newline at end of file");
        expect(lines).toEqual([
            {kind: "hunk", text: "@@ -0,0 +1 @@"},
            {kind: "add", text: "+<img src=x onerror=alert(1)>"},
            {kind: "meta", text: "\\ No newline at end of file"},
        ]);
    });

    it("handles CRLF and an empty diff", () => {
        expect(diffLines("@@ x\r\n+a\r\n")).toEqual([
            {kind: "hunk", text: "@@ x"},
            {kind: "add", text: "+a"},
        ]);
        expect(diffLines("")).toEqual([]);
    });
});
