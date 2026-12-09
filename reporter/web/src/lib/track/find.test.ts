import {describe, expect, it} from "vitest";
import {filterTrackers, findRows, nextSort, sortTrackers} from "./find";
import type {Tracker} from "./types";

const tracker = (account: string, kind: Tracker["kind"], unit: string | null, last: string | null): Tracker => ({
    journal: "main.journal",
    account,
    leaf: account.split(":").at(-1) ?? account,
    kind,
    unit,
    source: "declared",
    sourceNote: null,
    better: null,
    scale: null,
    from: null,
    missingCommodity: null,
    chips: [],
    goals: [],
    goalWarning: null,
    target: null,
    card:
        last === null
            ? null
            : {
                  span: "day",
                  label: "today",
                  start: null,
                  end: null,
                  value: null,
                  goal: null,
                  goalPeriod: null,
                  done: false,
                  today: null,
                  last,
                  streak: null,
                  days: [],
              },
    entries: 1,
});

const run = tracker("fitness:run", "sum", "mi", "2026-12-02");
const floss = tracker("habits:floss", "check", null, "2026-12-04");
const weight = tracker("body:weight", "level", "lb", "2026-12-05");
const mood = tracker("mood", "score", "pts", null);
const all = [weight, run, floss, mood];

describe("filterTrackers", () => {
    it("keeps trackers with every word in the account, kind or unit", () => {
        expect(filterTrackers(all, "").map((t) => t.account)).toEqual(["body:weight", "fitness:run", "habits:floss", "mood"]);
        expect(filterTrackers(all, "fit").map((t) => t.account)).toEqual(["fitness:run"]);
        expect(filterTrackers(all, "check").map((t) => t.account)).toEqual(["habits:floss"]);
        expect(filterTrackers(all, "LB").map((t) => t.account)).toEqual(["body:weight"]);
        expect(filterTrackers(all, "fitness mi").map((t) => t.account)).toEqual(["fitness:run"]);
        expect(filterTrackers(all, "fitness lb")).toEqual([]);
    });
});

describe("sortTrackers", () => {
    it("sorts by name, by the latest entry, or by kind", () => {
        expect(sortTrackers(all, "name").map((t) => t.account)).toEqual(["body:weight", "fitness:run", "habits:floss", "mood"]);
        expect(sortTrackers(all, "recent").map((t) => t.account)).toEqual(["body:weight", "habits:floss", "fitness:run", "mood"]);
        expect(sortTrackers(all, "kind").map((t) => t.kind)).toEqual(["check", "level", "score", "sum"]);
    });

    it("cycles", () => {
        expect(nextSort("name")).toBe("recent");
        expect(nextSort("recent")).toBe("kind");
        expect(nextSort("kind")).toBe("name");
    });
});

describe("findRows", () => {
    const reports = [
        {path: "reports/running.md", title: "Running log"},
        {path: "reports/money.md", title: "Money"},
    ];

    it("finds nothing without a query", () => {
        expect(findRows("", reports, all)).toEqual([]);
    });

    it("lists reports, then trackers, each marked", () => {
        const rows = findRows("run", reports, all);
        expect(rows.map((r) => [r.kind, r.label])).toEqual([
            ["report", "Running log"],
            ["tracker", "fitness:run"],
        ]);
        expect(rows[1]).toMatchObject({journal: "main.journal", account: "fitness:run", detail: "sum · mi"});
    });

    it("caps the rows", () => {
        expect(findRows("o", reports, all, 3)).toHaveLength(3);
    });
});
