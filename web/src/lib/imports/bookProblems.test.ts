import {describe, expect, it} from "vitest";
import {effectOfLeavingOut, fixWords, problemRows, problemsAsText, problemsTitle, readAmount, withListed} from "./bookProblems";
import type {BookFix, QbProblem} from "./importTypes";

const problem = (line: number, over: Partial<QbProblem> = {}): QbProblem => ({
    id: `p-${line}`,
    line,
    account: "Checking",
    text: "T-41.10\nPHardware",
    reason: "no date",
    fix: "date",
    amount: "-41.10",
    reconciled: false,
    ...over,
});

describe("UNIT bookProblems", () => {
    it("keeps a corrected record in the list, and drops one put right in the file", () => {
        const seen = [problem(4), problem(9), problem(20)];
        const rows = problemRows(seen, [seen[2]], new Map([["p-4", {id: "p-4", date: "2025-11-20"}]]), new Set(["p-20"]));
        expect(rows.map((row) => [row.problem.line, row.state])).toEqual([
            [4, "fixed"],
            [20, "skipped"],
        ]);
    });

    it("asks again about a record with a second fault, once the first is corrected", () => {
        const [date, amount] = [problem(4), problem(4, {reason: "no amount", fix: "amount"})];
        const dated = {id: "p-4", date: "2025-11-20"};
        const states = (listed: readonly QbProblem[], fix: BookFix, skipped: readonly string[] = []) =>
            problemRows([listed[0] ?? amount], listed, new Map([["p-4", fix]]), new Set(skipped)).map((row) => row.state);
        // The engine hasn't had the date yet.
        expect(states([date], dated)).toEqual(["fixed"]);
        expect(states([amount], dated)).toEqual(["open"]);
        expect(states([amount], dated, ["p-4"])).toEqual(["skipped"]);
        // Nothing here can correct what is wrong with it now.
        expect(states([problem(4, {fix: null})], dated)).toEqual(["open"]);
        expect(states([amount], {...dated, amount: "-7"})).toEqual(["fixed"]);
        expect(states([], {...dated, amount: "-7"})).toEqual(["fixed"]);
    });

    it("takes the newest words for a record it has, in file order", () => {
        const seen = withListed([problem(20)], [problem(4), problem(20, {reason: "no amount"})]);
        expect(seen.map(({line, reason}) => [line, reason])).toEqual([
            [4, "no date"],
            [20, "no amount"],
        ]);
    });

    it("says what leaving a record out does to its account", () => {
        expect(effectOfLeavingOut(problem(1), "Quicken")).toBe("Without it, Checking will show 41.10 more than in Quicken.");
        expect(effectOfLeavingOut(problem(1, {amount: "2500.00", reconciled: true}), "Quicken")).toBe(
            "Without it, Checking will show 2,500.00 less than in Quicken. It is marked reconciled there, so the reconciled total changes too."
        );
        expect(effectOfLeavingOut(problem(1, {amount: null}), "Quicken")).toContain("off by its amount");
        expect(effectOfLeavingOut(problem(1, {account: null}), "Quicken")).toContain("one transaction fewer");
    });

    it("counts the ones the engine didn't list as open", () => {
        const open = problemRows([problem(1)], [problem(1)], new Map(), new Set());
        expect(problemsTitle(open, 1_199)).toBe("1,200 records can't be read");
        expect(problemsTitle(problemRows([problem(1)], [problem(1)], new Map(), new Set(["p-1"])), 0)).toBe("1 record left out");
        expect(problemsTitle([], 0)).toBe("Every record can be read now");
    });

    it("reads an amount as people type one, and nothing else", () => {
        const read = (text: string): string | null => {
            const said = readAmount(text);
            return "amount" in said ? said.amount : null;
        };
        expect(["$1,234.5", "(12.00)", "-7", "+7", ".50", "12.", "−3.20"].map(read)).toEqual(["1234.5", "-12.00", "-7", "7", "0.50", "12", "-3.20"]);
        // A decimal comma is one, not thousands.
        expect(["12,50", "1.234,56", "(1.234,56)", "1,234"].map(read)).toEqual(["12.50", "1234.56", "-1234.56", "1234"]);
        expect(["", "abc", "1.2.3", "--4", "1e5", "12,34,56"].map(read)).toEqual([null, null, null, null, null, null]);
        expect(readAmount("")).toEqual({problem: "Type a number, such as -12.50."});
        expect(readAmount("12,34,56")).toMatchObject({problem: expect.stringContaining("two ways") as string});
    });

    it("says what a correction was, and writes the list out as text", () => {
        expect(fixWords({id: "p-1", date: "2025-11-20"})).toBe("Dated 2025-11-20");
        expect(fixWords({id: "p-1", amount: "-1290.00"})).toBe("Amount -1,290.00");
        expect(fixWords({id: "p-1", date: "2025-11-20", amount: "-7.00"})).toBe("Dated 2025-11-20, amount -7.00");
        expect(problemsAsText([problem(4), problem(9, {account: null})])).toBe(
            "Line 4, Checking: no date\nT-41.10\nPHardware\n\nLine 9: no date\nT-41.10\nPHardware\n"
        );
    });
});
