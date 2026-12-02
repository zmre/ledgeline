import {describe, expect, it} from "vitest";
import {isBelowLg, isBelowMd, LG_REM, MD_REM} from "./appWidth.svelte";

describe("isBelowMd", () => {
    it("matches app.css's md breakpoint (48rem)", () => {
        expect(MD_REM).toBe(48);
        expect(isBelowMd(767, 16)).toBe(true);
        expect(isBelowMd(768, 16)).toBe(false);
    });

    it("moves with the interface scale, as the container query does", () => {
        // 1024px at 200 % is 32rem: a phone layout.
        expect(isBelowMd(1024, 32)).toBe(true);
        expect(isBelowMd(390, 11.2)).toBe(true);
        expect(isBelowMd(600, 11.2)).toBe(false);
    });

    it("treats an unmeasured width as the desktop layout", () => {
        expect(isBelowMd(null, 16)).toBe(false);
    });
});

describe("isBelowLg", () => {
    it("matches theme.css's lg breakpoint (64rem) and the interface scale", () => {
        expect(LG_REM).toBe(64);
        expect(isBelowLg(1023, 16)).toBe(true);
        expect(isBelowLg(1024, 16)).toBe(false);
        expect(isBelowLg(1280, 32)).toBe(true);
        expect(isBelowLg(null, 16)).toBe(false);
    });
});
