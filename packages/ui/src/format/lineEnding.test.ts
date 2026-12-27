import {describe, expect, it} from "vitest";
import {lineEndingOf, withLineEnding} from "./lineEnding";

describe("report line endings", () => {
    it("is CRLF when the text has a CRLF break", () => {
        expect(lineEndingOf("a\r\nb\r\n")).toBe("\r\n");
        expect(lineEndingOf("a\nb\n")).toBe("\n");
        expect(lineEndingOf("")).toBe("\n");
    });

    it("rewrites every break, mixed or not", () => {
        expect(withLineEnding("a\nb\r\nc\rd", "\r\n")).toBe("a\r\nb\r\nc\r\nd");
        expect(withLineEnding("a\r\nb\r\n", "\n")).toBe("a\nb\n");
    });
});
