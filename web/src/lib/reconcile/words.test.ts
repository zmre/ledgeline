import {describe, expect, it, vi} from "vitest";
import {cmp, dec, type Dec} from "#lib/domain/money.js";
import {bankBalanceOf} from "./bank";
import {readTarget, reconcileHref} from "./href";
import {accountName, asPrinted, asSentence, longDay, periodInline, periodName, plural, size} from "./words";

vi.mock("$app/paths", () => ({resolve: (path: string) => path}));

const eq = (a: Dec, b: Dec): boolean => cmp(a, b) === 0;
const TODAY = "2026-12-30";

describe("how the page says things", () => {
    it("names a statement by its month when it ends with it", () => {
        expect(periodName("2026-03-31", TODAY)).toBe("March");
        expect(periodName("2024-02-29", TODAY)).toBe("February 2024");
        expect(periodName("2026-03-12", TODAY)).toBe("The Mar 12 statement");
        expect(periodInline("2026-03-12", TODAY)).toBe("the Mar 12 statement");
    });

    it("says the year only when it isn't this one", () => {
        expect(longDay("2026-03-31", TODAY)).toBe("March 31");
        expect(longDay("2025-03-31", TODAY)).toBe("March 31, 2025");
    });

    it("counts, and names an account by its last part", () => {
        expect(plural(1, "entry", "entries")).toBe("1 entry");
        expect(plural(1234, "tick")).toBe("1,234 ticks");
        expect(accountName("assets:bank:checking")).toBe("Checking");
    });

    it("turns a card's amounts the way its statement prints them, and leaves zero alone", () => {
        expect(eq(asPrinted(dec(-500n, 2), true), dec(500n, 2))).toBe(true);
        expect(asPrinted(dec(0n, 2), true).m).toBe(0n);
        expect(eq(asPrinted(dec(-500n, 2), false), dec(-500n, 2))).toBe(true);
        expect(size(dec(-500n, 2)).m).toBe(500n);
    });
});

describe("the engine's reasons", () => {
    it("become sentences of their own", () => {
        expect(asSentence("nothing was written: it takes out the entry that closed it")).toBe("It takes out the entry that closed it.");
        expect(asSentence("This entry closed the statement.")).toBe("This entry closed the statement.");
    });
});

describe("the page's address", () => {
    it("reads back what it was given", () => {
        const target = {account: "assets:bank:old checking", commodity: "$", date: "2026-03-31", reopen: true};
        const href = reconcileHref(target);
        expect(readTarget(new URL(href, "http://x").searchParams)).toEqual({...target, changed: false});
        expect(reconcileHref()).toBe("/reconcile");
    });
});

describe("the bank's own balance", () => {
    const linked = (overrides: Record<string, unknown> = {}) =>
        ({journalAccount: "assets:bank:checking", balanceSign: 1, bankBalance: {date: "2026-03-31T10:00:00", amount: "1730.20"}, ...overrides}) as never;

    it("is offered with its day, in the journal's sign", () => {
        const bank = bankBalanceOf([linked()], "assets:bank:checking", "$", "$");
        expect(bank?.date).toBe("2026-03-31");
        expect(eq(bank!.amount, dec(173020n, 2))).toBe(true);
        expect(eq(bankBalanceOf([linked({balanceSign: -1})], "assets:bank:checking", "$", "$")!.amount, dec(-173020n, 2))).toBe(true);
    });

    it("is not offered in another currency, for another account, or when the bank gave none", () => {
        expect(bankBalanceOf([linked()], "assets:bank:checking", "EUR", "$")).toBeNull();
        expect(bankBalanceOf([linked()], "assets:bank:savings", "$", "$")).toBeNull();
        expect(bankBalanceOf([linked({bankBalance: null})], "assets:bank:checking", "$", "$")).toBeNull();
        expect(bankBalanceOf([linked({bankBalance: {date: "2026-03-31", amount: "about 5"}})], "assets:bank:checking", "$", "$")).toBeNull();
    });
});
