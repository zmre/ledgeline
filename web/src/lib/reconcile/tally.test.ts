import {describe, expect, it} from "vitest";
import {cmp, dec, type Dec} from "#lib/domain/money.js";
import {rowWire, sessionWire} from "#lib/testing/reconcileFixture.js";
import {balancesOf, carry, differenceOf, exactly, find, SHOW_STEP, sectionsOf, startingPoint, sumTicked, withTicks} from "./tally";
import type {Session} from "./types";
import {decodeSession} from "./wire";

const eq = (a: Dec, b: Dec): boolean => cmp(a, b) === 0;
const session = (rows: Record<string, unknown>[], overrides: Record<string, unknown> = {}): Session => decodeSession(sessionWire(rows, overrides));
const cents = (value: number) => dec(BigInt(value), 2);
const ids = (rows: readonly {id: string}[]) => rows.map((row) => row.id);

const MARCH = [
    rowWire("a", "2026-03-10", "Green Grocer", -10000),
    rowWire("b", "2026-03-20", "Card payment", -20000, {others: ["liabilities:visa"]}),
    rowWire("c", "2026-03-28", "Check to landlord", -30000, {code: "1007", others: ["expenses:rent"]}),
    rowWire("d", "2026-03-31", "Bank fee", -1000),
];

describe("the sums", () => {
    const march = session(MARCH);
    const ticked = exactly(["a", "b", "d"]);

    it("adds up only what is ticked, from where the statement starts", () => {
        expect(eq(sumTicked(march.opening, march.rows, ticked), cents(69000))).toBe(true);
    });

    it("runs the balance over the ticked rows alone", () => {
        const balances = balancesOf(march.opening, march.rows, ticked);
        expect([...balances.keys()]).toEqual(["a", "b", "d"]);
        expect(eq(balances.get("b")!, cents(70000))).toBe(true);
        expect(balances.has("c")).toBe(false);
    });

    it("is off by the statement less that, and by nothing at all before there is a statement", () => {
        expect(eq(differenceOf(march, cents(68500), ticked)!, cents(-500))).toBe(true);
        expect(differenceOf(march, null, ticked)).toBeNull();
    });

    it("reads a card's statement as money owed", () => {
        const card = session([rowWire("x", "2026-03-02", "Diner", -4000)], {owed: true, opening: {mantissa: "-10000", places: 2}});
        expect(eq(differenceOf(card, cents(14000), exactly(["x"]))!, cents(0))).toBe(true);
    });

    it("keeps an exact sum of many small amounts", () => {
        const rows = Array.from({length: 1000}, (_, i) => rowWire(`r${i}`, "2026-03-01", "Tiny", 1));
        const many = session(rows, {opening: {mantissa: "0", places: 0}});
        expect(eq(sumTicked(many.opening, many.rows, exactly(ids(many.rows))), cents(1000))).toBe(true);
    });

    it("ticks and unticks without changing the set it was given", () => {
        const before = exactly(["a"]);
        expect([...withTicks(before, ["b", "c"], true)]).toEqual(["a", "b", "c"]);
        expect([...withTicks(before, ["a"], false)]).toEqual([]);
        expect([...before]).toEqual(["a"]);
    });
});

describe("what is shown", () => {
    const older = Array.from({length: 612}, (_, i) => rowWire(`o${i}`, "2019-05-01", "Old", -100, {group: "older", index: i}));

    it("folds old entries that were never reconciled into one line, and brings them out in steps", () => {
        const all = session([...older, ...MARCH]);
        expect(sectionsOf(all).map(({key, rows, folded}) => [key, rows.length, folded.length])).toEqual([
            ["older", 0, 612],
            ["current", 4, 0],
        ]);
        const [some] = sectionsOf(all, {older: SHOW_STEP});
        expect([some.rows.length, some.folded.length]).toEqual([SHOW_STEP, 412]);
        // The newest first: those are the ones worth a look.
        expect(some.rows.at(-1)?.id).toBe("o611");
    });

    it("shows what is waiting first, and what is dated after last and folded", () => {
        const mixed = session([
            rowWire("late", "2026-04-02", "Lunch", -900, {group: "after"}),
            ...MARCH,
            rowWire("check", "2026-02-20", "Old check", -5000, {group: "waiting"}),
        ]);
        expect(sectionsOf(mixed).map(({key, rows, folded}) => [key, ids(rows), folded.length])).toEqual([
            ["waiting", ["check"], 0],
            ["current", ["a", "b", "c", "d"], 0],
            ["after", [], 1],
        ]);
    });

    it("shows only the last weeks of an account's first statement when it is long", () => {
        const long = Array.from({length: 70}, (_, i) => rowWire(`e${i}`, "2025-11-05", "Earlier", -100, {index: i}));
        const first = session([...long, ...MARCH], {previous: null});
        expect(sectionsOf(first).map(({key, rows, folded}) => [key, rows.length, folded.length])).toEqual([
            ["early", 0, 70],
            ["current", 4, 0],
        ]);
        expect(sectionsOf(session(MARCH, {previous: null}))).toHaveLength(1);
    });
});

describe("finding", () => {
    const {rows} = session(MARCH);

    it("finds an amount whichever way it is signed, a check number, a payee and a category", () => {
        expect(ids(find(rows, "10", cents(1000)))).toEqual(["d"]);
        expect(ids(find(rows, "1007", cents(100700)))).toEqual(["c"]);
        expect(ids(find(rows, "grocer", null))).toEqual(["a"]);
        expect(ids(find(rows, "visa", null))).toEqual(["b"]);
        expect(find(rows, "  ", null)).toEqual([]);
        expect(find(rows, "99", cents(9900))).toEqual([]);
    });
});

describe("carrying ticks over a change to the books", () => {
    const before = session(MARCH);
    const ticked = exactly(["a", "b"]);

    it("keeps a tick wherever its entry has moved to", () => {
        const after = session([rowWire("new", "2026-03-02", "Bakery", -500, {index: 1}), ...MARCH.map((row) => ({...row, index: 40}))]);
        const {ticked: next, lost} = carry(before, after, ticked);
        expect([...next]).toEqual(["a", "b"]);
        expect(lost).toEqual([]);
    });

    it("names the ticks whose entries changed or went", () => {
        const after = session(MARCH.filter((row) => row.id !== "a"));
        const {ticked: next, lost} = carry(before, after, ticked);
        expect([...next]).toEqual(["b"]);
        expect(lost.map((tick) => tick.description)).toEqual(["Green Grocer"]);
    });

    it("follows the entry that was edited here, even when its new date moved it", () => {
        const at = MARCH.map((row, index) => ({...row, index}));
        const same = session([{...at[0], id: "a2"}, ...at.slice(1)]);
        expect([...carry(session(at), same, ticked, {edited: 0}).ticked]).toEqual(["b", "a2"].sort());
        const moved = session([...at.slice(1), {...at[0], id: "a3", index: 9}]);
        const carried = carry(session(at), moved, ticked, {edited: 0});
        expect(carried.ticked.has("a3")).toBe(true);
        expect(carried.lost).toEqual([]);
    });

    it("ticks an entry added from the page, and not one another program added", () => {
        const after = session([...MARCH, rowWire("n", "2026-03-30", "Missing", -700)]);
        expect(carry(before, after, ticked, {tickNew: true}).ticked.has("n")).toBe(true);
        expect(carry(before, after, ticked).ticked.has("n")).toBe(false);
    });

    // Entries that say the same are numbered in order, so with one of them
    // changed the numbers of the rest move up.
    const alike = (n: number) =>
        Array.from({length: n}, (_, at) => rowWire(at === 0 ? "coffee" : `coffee#${at + 1}`, "2026-03-05", "Coffee", -400, {index: 20 + at}));
    const put = (index: number) => rowWire("put-right", "2026-03-05", "Coffee", -450, {index});

    it("leaves the tick on one of two alike when the other is changed", () => {
        const after = session([put(20), rowWire("coffee", "2026-03-05", "Coffee", -400, {index: 21})]);
        for (const change of [{edited: 20}, {}]) {
            const {ticked: next, lost} = carry(session(alike(2)), after, new Set(["coffee#2"]), change);
            expect([[...next], lost]).toEqual([["coffee"], []]);
        }
    });

    it("takes the tick along with the one of three alike that was put right here", () => {
        const after = session([put(20), ...alike(2).map((row, at) => ({...row, index: 21 + at}))]);
        const {ticked: next, lost} = carry(session(alike(3)), after, new Set(["coffee", "coffee#2", "coffee#3"]), {edited: 20});
        expect([[...next].sort(), lost]).toEqual([["coffee", "coffee#2", "put-right"], []]);
    });

    it("names one of two alike as gone when both were ticked and only one is left", () => {
        const {ticked: next, lost} = carry(session(alike(2)), session(alike(1)), new Set(["coffee", "coffee#2"]));
        expect([[...next], lost.length]).toEqual([["coffee"], 1]);
    });

    it("drops the tick of an entry now dated after the statement", () => {
        const after = session(MARCH.map((row) => (row.id === "a" ? {...row, group: "after"} : row)));
        expect([...carry(before, after, ticked).ticked]).toEqual(["b"]);
    });
});

describe("where a first statement could start", () => {
    it("is what the cleared entries come to", () => {
        const rows = MARCH.map((row, i) => (i < 2 ? {...row, status: "cleared"} : row));
        const start = startingPoint(session(rows, {previous: null}))!;
        expect(start.which).toBe("cleared");
        expect(start.ids).toEqual(["a", "b"]);
        expect(eq(start.statement, cents(70000))).toBe(true);
    });

    it("is every entry when none is cleared, and nothing once there was a statement", () => {
        expect(startingPoint(session(MARCH, {previous: null}))?.which).toBe("all");
        expect(startingPoint(session(MARCH))).toBeNull();
        expect(startingPoint(session([], {previous: null}))).toBeNull();
    });

    it("is said as money owed on a card", () => {
        const start = startingPoint(session([rowWire("x", "2026-03-02", "Diner", -4000)], {previous: null, owed: true, opening: {mantissa: "0", places: 2}}))!;
        expect(eq(start.statement, cents(4000))).toBe(true);
    });
});
