import {describe, expect, it} from "vitest";
import {
    cardSummary,
    doneToday,
    chosenTags,
    complete,
    completions,
    csvNote,
    newTrackerAccounts,
    noTemplate,
    ringFraction,
    shiftDate,
    streakText,
    toggleChip,
    withUnit,
} from "./format";
import type {Card, Entry, Tracker} from "./types";

const card = (over: Partial<Card> = {}): Card => ({
    span: "week",
    label: "this week",
    start: "2026-12-07",
    end: "2026-12-14",
    value: "7.5",
    goal: "20",
    goalPeriod: "weekly",
    done: false,
    today: null,
    last: "2026-12-07",
    streak: {current: 2, best: 5, span: "week"},
    days: [],
    ...over,
});

const tracker = (over: Partial<Tracker> = {}): Tracker => ({
    journal: "main.journal",
    account: "fitness:run",
    leaf: "run",
    kind: "sum",
    unit: "mi",
    source: "declared",
    sourceNote: null,
    better: "up",
    scale: null,
    from: null,
    missingCommodity: null,
    chips: [],
    goals: [],
    goalWarning: null,
    target: null,
    card: card(),
    entries: 3,
    ...over,
});

describe("rings", () => {
    it("fill toward the goal and stop at full", () => {
        expect(ringFraction(card())).toBeCloseTo(0.375);
        expect(ringFraction(card({value: "30"}))).toBe(1);
        expect(ringFraction(card({value: null}))).toBe(0);
        expect(ringFraction(card({goal: null}))).toBeNull();
        expect(ringFraction(null)).toBeNull();
    });

    it("for a level or a down goal, are full at or under it", () => {
        const level = card({span: null, value: "180", goal: "175"});
        expect(ringFraction(level)).toBeCloseTo(175 / 180);
        expect(ringFraction(card({span: null, value: "170", goal: "175"}))).toBe(1);
        expect(ringFraction(card({value: "1800", goal: "2000"}), "down")).toBe(1);
    });

    it("for a level that should go up, fill from below", () => {
        expect(ringFraction(card({span: null, value: "40", goal: "50"}), "up")).toBeCloseTo(0.8);
        expect(ringFraction(card({span: null, value: "52", goal: "50"}), "up")).toBe(1);
    });

    it("fill toward a negative goal (income, a liability) as the entries go below zero", () => {
        expect(ringFraction(card({value: "-400", goal: "-1000"}))).toBeCloseTo(0.4);
        expect(ringFraction(card({value: "-1200", goal: "-1000"}))).toBe(1);
        expect(ringFraction(card({value: "100", goal: "-1000"}))).toBe(0);
    });
});

describe("card text", () => {
    it("reads value against goal, or a check's day", () => {
        expect(cardSummary(tracker())).toBe("7.5 / 20 mi this week");
        expect(cardSummary(tracker({kind: "check", unit: null, card: card({span: "day", done: true})}))).toBe("done today");
        expect(cardSummary(tracker({card: card({goal: null, value: null, label: null})}))).toBe("– latest");
        expect(withUnit("4", null)).toBe("4");
    });

    it("says the streak, and the best when it is longer", () => {
        expect(streakText(card())).toBe("2 weeks · best 5 weeks");
        expect(streakText(card({streak: {current: 1, best: 1, span: "day"}}))).toBe("1 day");
        expect(streakText(card({streak: null}))).toBeNull();
    });
});

describe("dates and chips", () => {
    it("shift local dates across months", () => {
        expect(shiftDate("2026-12-01", -1)).toBe("2026-11-30");
        expect(shiftDate("2026-12-31", 1)).toBe("2027-01-01");
    });

    it("toggle a chip value on and off", () => {
        const on = toggleChip({}, "type", "trail");
        expect(chosenTags(on)).toEqual([{name: "type", value: "trail"}]);
        expect(toggleChip(on, "type", "road")).toEqual({type: "road"});
        expect(toggleChip(on, "type", "trail")).toEqual({});
    });
});

describe("quick log completion", () => {
    const names = [
        {account: "fitness:run", leaf: "run"},
        {account: "habits:floss", leaf: "floss"},
    ];

    it("completes the last word to a tracker", () => {
        expect(completions("3.1 ru", names)).toEqual(["run"]);
        expect(completions("fit", names)).toEqual(["fitness:run"]);
        expect(completions("3.1", names)).toEqual([]);
        expect(completions("", names)).toEqual([]);
        expect(complete("3.1 ru", "run")).toBe("3.1 run ");
        const twins = [...names, ...names];
        expect(completions("fit", twins)).toEqual(["fitness:run"]);
    });
});

describe("the accounts a new tracker is offered", () => {
    it("are its journal's, without the ones that are trackers already", () => {
        const accounts = [
            {journal: "a.journal", account: "fitness:run", unit: "mi"},
            {journal: "a.journal", account: "reading:books", unit: null},
            {journal: "b.journal", account: "fitness:run", unit: "mi"},
            {journal: "b.journal", account: "assets:cash", unit: "$"},
        ];
        const run = tracker({journal: "a.journal", account: "fitness:run", source: "declared"});
        expect(newTrackerAccounts(accounts, [run], "a.journal")).toEqual(["reading:books"]);
        expect(newTrackerAccounts(accounts, [run], "b.journal")).toEqual(["fitness:run", "assets:cash"]);
        // One only guessed from its postings can still be made one.
        expect(newTrackerAccounts(accounts, [{...run, source: "inferred"}], "a.journal")).toContain("fitness:run");
        expect(newTrackerAccounts([], [run], "a.journal")).toEqual([]);
    });
});

describe("entries from CSV data", () => {
    const entry: Entry = {date: "2026-12-01", value: "4000", unit: "steps", note: "", tags: [], file: "main.journal", line: 3, rules: null};
    const fromCsv: Entry = {...entry, file: "steps.csv", rules: "steps.csv.rules"};

    it("say which row and rules made them", () => {
        expect(csvNote(entry)).toBeNull();
        expect(csvNote(fromCsv)).toContain("line 3 of steps.csv, by the rules in steps.csv.rules");
    });

    it("can't be templates, nor can those in time files", () => {
        expect(noTemplate(entry)).toBeNull();
        expect(noTemplate(fromCsv)).toContain("CSV");
        expect(noTemplate({...entry, file: "day.timedot"})).toContain("time file");
    });
});

describe("a check done today", () => {
    const day = (date: string, done: boolean) => ({date, value: done ? "1" : null, done, rest: false});
    const week = (done: boolean, days: Card["days"]): Card => ({
        span: "week",
        label: "this week",
        start: null,
        end: null,
        value: "1",
        goal: "3",
        goalPeriod: "weekly",
        done,
        today: null,
        last: null,
        streak: null,
        days,
    });

    it("follows today's dot, not the week's goal", () => {
        expect(doneToday(week(true, [day("2026-12-26", true), day("2026-12-27", false)]))).toBe(false);
        expect(doneToday(week(false, [day("2026-12-27", false), day("2026-12-28", true)]))).toBe(true);
        expect(doneToday(null)).toBe(false);
    });
});
