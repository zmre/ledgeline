import {describe, expect, it} from "vitest";
import {dayMonth, dayMonthYear, shortDay, shortMonth, yearOf, yearRuns} from "./dates";

const TODAY = "2026-12-11";

describe("UNIT dayMonth / dayMonthYear", () => {
    it("writes the short month and the day without a leading zero", () => {
        expect(dayMonth("2026-11-07")).toBe("Nov 7");
        expect(dayMonthYear("2025-11-17")).toBe("Nov 17, 2025");
    });

    it("hands back anything that is not an ISO date unchanged", () => {
        expect(dayMonth("soon")).toBe("soon");
        expect(dayMonthYear("2026-13-01")).toBe("2026-13-01");
        expect(yearOf("")).toBeNull();
    });
});

describe("UNIT shortDay", () => {
    it("drops the year only when it is the current one", () => {
        expect(shortDay("2026-01-05", TODAY)).toBe("Jan 5");
        expect(shortDay("2025-12-31", TODAY)).toBe("Dec 31, 2025");
        expect(shortDay("2027-01-01", TODAY)).toBe("Jan 1, 2027");
    });

    it("never shifts a day across a time zone", () => {
        expect(shortDay("2026-01-01", TODAY)).toBe("Jan 1");
    });
});

describe("UNIT yearRuns", () => {
    const rows = (dates: string[]): {date: string}[] => dates.map((date) => ({date}));
    const shape = (runs: ReturnType<typeof yearRuns<{date: string}>>): [string | null, string[]][] =>
        runs.map((run) => [run.year, run.items.map((item) => item.date)]);

    it("needs no bar when every row is in the current year", () => {
        expect(shape(yearRuns(rows(["2026-01-02", "2026-11-30"]), (r) => r.date, TODAY))).toEqual([[null, ["2026-01-02", "2026-11-30"]]]);
    });

    it("is empty for an empty list", () => {
        expect(yearRuns([], (r: {date: string}) => r.date, TODAY)).toEqual([]);
    });

    it("groups consecutive rows by year, in the list's own order", () => {
        const sorted = rows(["2024-12-30", "2025-03-01", "2025-07-04", "2026-01-01"]);
        expect(shape(yearRuns(sorted, (r) => r.date, TODAY))).toEqual([
            ["2024", ["2024-12-30"]],
            ["2025", ["2025-03-01", "2025-07-04"]],
            ["2026", ["2026-01-01"]],
        ]);
        expect(shape(yearRuns([...sorted].reverse(), (r) => r.date, TODAY)).map(([year]) => year)).toEqual(["2026", "2025", "2024"]);
    });

    it("labels the current year too once any other year is present", () => {
        expect(shape(yearRuns(rows(["2025-12-31", "2026-01-01"]), (r) => r.date, TODAY))).toEqual([
            ["2025", ["2025-12-31"]],
            ["2026", ["2026-01-01"]],
        ]);
    });

    it("keeps an undated row in the run it sits in", () => {
        expect(shape(yearRuns(rows(["2025-01-01", "?", "2026-02-02"]), (r) => r.date, TODAY))).toEqual([
            ["2025", ["2025-01-01", "?"]],
            ["2026", ["2026-02-02"]],
        ]);
    });
});

describe("UNIT shortMonth", () => {
    it("names the year only when it is not the current one", () => {
        expect(shortMonth("2026-11", TODAY)).toBe("Nov");
        expect(shortMonth("2025-11", TODAY)).toBe("Nov 2025");
        expect(shortMonth("nope", TODAY)).toBe("nope");
    });
});
