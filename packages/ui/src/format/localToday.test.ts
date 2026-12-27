import {describe, expect, it} from "vitest";
import {localToday} from "./localToday";

describe("localToday", () => {
    it("reads the local day, padded, at both ends of it", () => {
        expect(localToday(new Date(2026, 0, 5, 0, 0, 1))).toBe("2026-01-05");
        expect(localToday(new Date(2026, 11, 31, 23, 59, 59))).toBe("2026-12-31");
    });
});
