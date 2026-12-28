import {describe, expect, it} from "vitest";
import {hledgerRegExp} from "./hledgerRegex.js";

/** Each answer is hledger 2.0.99's (`hledger accounts PATTERN`, 2026-12-28). */
describe("hledgerRegExp", () => {
    const matches = (pattern: string, account: string) => hledgerRegExp(pattern)?.test(account);

    it("matches what hledger matches", () => {
        for (const [pattern, account] of [
            ["INV", "assets:inv"],
            ["[[:alpha:]]+:inv", "assets:broker:inv"],
            ["[[:digit:]]k$", "assets:401k"],
            [String.raw`\d`, "assets:broker:d"],
            [String.raw`\<inv\>`, "assets:inv:a"],
            [String.raw`[\d]`, "a\\b"],
            ["[]a]", "x]"],
            ["o{2}", "assets:food"],
            ["{gift", "assets:{gift}"],
            ["x{,2}", "x{,2}"],
            ["^assets:(inv|broker)(:|$)", "assets:broker"],
            ["()", "anything"],
        ] as const)
            expect(matches(pattern, account), pattern).toBe(true);
    });

    it("doesn't match what hledger doesn't", () => {
        for (const [pattern, account] of [
            [String.raw`\d`, "assets:401k"],
            [String.raw`\w`, "assets:inv"],
            [String.raw`\<nv`, "assets:inv"],
            ["[[:alpha:]]k$", "assets:401k"],
            [".x", "x"],
        ] as const)
            expect(matches(pattern, account), pattern).toBe(false);
    });

    it("refuses what hledger refuses", () => {
        for (const pattern of ["inv(?:a)", "(?i)a", "a*?", "a**", "*a", "a|", "|a", "(a|)", "a{2", "a{2x}", "a{3,2}", "{2}", "(", ")", "[", "a\\"])
            expect(hledgerRegExp(pattern), pattern).toBeNull();
    });
});
