// The shared display primitives (DRY-6). Each of these replaced two or more
// drifted copies, so the tests pin the ONE behaviour that won.

import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import {absDec, commodityName, DEFAULT_AMOUNT_STYLE, EM_DASH, fmt, fmtSignedAmount, fmtSignedPct, ZERO} from "./amounts";
import {colorAt, DEFAULT_PALETTE, OTHER_LABEL} from "./palette";
import {NEUTRAL_CLASS, sentimentClass, signClass} from "./sign";

describe("UNIT signClass", () => {
    it("is green above zero and red below it", () => {
        expect(signClass(1)).toBe("text-success");
        expect(signClass(-1)).toBe("text-error-text");
        expect(signClass(1n)).toBe("text-success");
        expect(signClass(-1n)).toBe("text-error-text");
    });

    it("is NEUTRAL at exactly zero — not green", () => {
        // `HoldingsStats` carried a copy taking an already-computed `negative:
        // boolean`, so a gain of exactly zero fell to the else-branch and was
        // announced in success green.
        expect(signClass(0)).toBe(NEUTRAL_CLASS);
        expect(signClass(0n)).toBe(NEUTRAL_CLASS);
        expect(signClass(0)).not.toBe("text-success");
    });

    it("is neutral for an absent figure", () => {
        expect(signClass(null)).toBe(NEUTRAL_CLASS);
    });
});

describe("UNIT sentimentClass colours by whether the change is welcome", () => {
    it("reads the same delta oppositely for revenue and expenses", () => {
        expect(sentimentClass(50, true)).toBe("text-success"); // revenue up: good
        expect(sentimentClass(50, false)).toBe("text-error-text"); // expenses up: bad
        expect(sentimentClass(-50, true)).toBe("text-error-text");
        expect(sentimentClass(-50, false)).toBe("text-success");
    });

    it("is neutral at zero and for an absent figure, whichever way is good", () => {
        expect(sentimentClass(0, true)).toBe(NEUTRAL_CLASS);
        expect(sentimentClass(0, false)).toBe(NEUTRAL_CLASS);
        expect(sentimentClass(null, true)).toBe(NEUTRAL_CLASS);
    });
});

describe("UNIT fmtSignedPct — one rendering of a signed percent", () => {
    it("signs positives with '+' and one decimal", () => {
        expect(fmtSignedPct(21.256)).toBe("+21.3%");
    });

    it("uses the typographic minus U+2212, never an ASCII hyphen", () => {
        // The holdings copy used ASCII, the insights copy U+2212.
        expect(fmtSignedPct(-3.44)).toBe("−3.4%");
        expect(fmtSignedPct(-3.44)).not.toContain("-");
    });

    it("leaves zero unsigned", () => {
        expect(fmtSignedPct(0)).toBe("0.0%");
    });

    it("renders an absent percent as the em-dash", () => {
        expect(fmtSignedPct(null)).toBe(EM_DASH);
    });
});

describe("UNIT the default AmountStyle groups thousands", () => {
    it("renders 1,234.56 rather than 1234.56", () => {
        // Five literal copies existed in two behaviours; the chart module's had
        // `digitGroups: null`, so a commodity with no style charted ungrouped.
        expect(fmt("$", dec(123456n, 2), new Map())).toBe("$1,234.56");
        expect(DEFAULT_AMOUNT_STYLE.digitGroups).not.toBeNull();
    });

    it("still prefers a style the journal actually supplied", () => {
        const styles = new Map([["$", {...DEFAULT_AMOUNT_STYLE, digitGroups: null}]]);
        expect(fmt("$", dec(123456n, 2), styles)).toBe("$1234.56");
    });
});

describe("UNIT fmtSignedAmount", () => {
    it("signs the amount and formats its magnitude", () => {
        expect(fmtSignedAmount(dec(123456n, 2), "$", new Map())).toBe("+$1,234.56");
        expect(fmtSignedAmount(dec(-4000n, 2), "$", new Map())).toBe("−$40.00");
        expect(fmtSignedAmount(null, "$", new Map())).toBe(EM_DASH);
    });

    it("gives no sign to an amount too small to show, such as what a division leaves behind", () => {
        expect(fmtSignedAmount(dec(-4n, 12), "$", new Map())).toBe("$0.00");
        expect(fmtSignedAmount(dec(4n, 12), "$", new Map())).toBe("$0.00");
        // Small, but shown.
        expect(fmtSignedAmount(dec(-4n, 3), "$", new Map())).toBe("−$0.004");
    });
});

describe("UNIT absDec / ZERO", () => {
    it("absDec returns the magnitude and leaves a non-negative input alone", () => {
        expect(absDec(dec(-5n, 2))).toEqual(dec(5n, 2));
        const positive = dec(5n, 2);
        expect(absDec(positive)).toBe(positive); // same reference: no needless allocation
    });

    it("ZERO is an exact zero", () => {
        expect(ZERO.m).toBe(0n);
    });
});

describe("UNIT the categorical palette folds, never cycles", () => {
    const P = DEFAULT_PALETTE;

    it("has distinct slots", () => {
        expect(P.categorical.length).toBeGreaterThan(0);
        expect(new Set(P.categorical).size).toBe(P.categorical.length);
    });

    it("hands out each slot in fixed order", () => {
        P.categorical.forEach((hex, i) => expect(colorAt(P, i)).toBe(hex));
    });

    it("folds past the last slot to the muted tail colour instead of reusing slot 1", () => {
        // `ChartWidget` did `PALETTE[slot++ % PALETTE.length]` over a 6-entry
        // copy, so a 7th account was painted slot 1's blue and became
        // indistinguishable from the 1st — the dataviz non-negotiable.
        expect(colorAt(P, P.categorical.length)).toBe(P.other);
        expect(colorAt(P, P.categorical.length)).not.toBe(P.categorical[0]);
        expect(colorAt(P, 99)).toBe(P.other);
    });

    it("keeps the tail colour out of the categorical slots", () => {
        expect(P.categorical).not.toContain(P.other);
    });

    it("keeps the flow pair distinct from each other and from every categorical slot", () => {
        expect(P.flowIn).not.toBe(P.flowOut);
        expect(P.categorical).not.toContain(P.flowIn);
        expect(P.categorical).not.toContain(P.flowOut);
    });

    it("names the folded tail once", () => {
        expect(OTHER_LABEL).toBe("(other)");
    });
});

describe('UNIT the bare-number commodity ""', () => {
    it("formats with no currency label, in its own style", () => {
        const styles = new Map([["", {...DEFAULT_AMOUNT_STYLE, decimalPoint: ",", digitGroups: [".", [3]] as [string, number[]]}]]);
        expect(fmt("", dec(250_000n, 2), styles)).toBe("2.500,00");
        expect(fmt("", dec(-8412n, 2), new Map())).toBe("-84.12");
        expect(fmtSignedAmount(dec(150_000n, 2), "", new Map())).toBe("+1,500.00");
    });

    it("is named in a sentence as bare numbers, every other commodity by its symbol", () => {
        expect(commodityName("")).toBe("bare numbers");
        expect(commodityName("$")).toBe("$");
        expect(commodityName("EUR")).toBe("EUR");
    });
});
