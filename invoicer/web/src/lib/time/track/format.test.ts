// Track's pure helpers: a running timer as people read it, the platform key
// hints, the day card, and the optimistic toggle.
import {describe, expect, it} from "vitest";
import {
    accountLabel,
    addMinutes,
    dayCardRows,
    dayCardText,
    dayHeading,
    elapsedText,
    isRunningShows,
    optimisticStop,
    optimisticToggle,
    rememberedOf,
    runningSeconds,
    slotAria,
    slotHint,
    slotName,
    slotSeconds,
    slotTitle,
    stopHint,
    type RunningShows,
} from "./format.js";
import {durationText} from "../duration.js";
import {running, trackState, withOther} from "./fixtures.js";

describe("UNIT time durations", () => {
    it("counts a running timer in whole minutes, never seconds", () => {
        expect(elapsedText(0)).toBe("0m");
        expect(elapsedText(59.9)).toBe("0m");
        expect(elapsedText(60)).toBe("1m");
        expect(elapsedText(12 * 60 + 59)).toBe("12m");
        expect(elapsedText(3600 + 5 * 60 + 9)).toBe("1h 05m");
        expect(elapsedText(3600 + 22 * 60 + 9)).toBe("1h 22m");
        expect(elapsedText(-5)).toBe("0m");
        for (const seconds of [1, 42.7, 125, 3599, 7322]) expect(elapsedText(seconds)).not.toMatch(/s$/);
    });

    it("knows the three running-figure choices and nothing else", () => {
        for (const shows of ["account", "day", "session"]) expect(isRunningShows(shows)).toBe(true);
        for (const other of ["Account", "week", "", null, undefined, 1]) expect(isRunningShows(other)).toBe(false);
    });

    it("names an account without a label by its parts", () => {
        expect(accountLabel("clients:acme:tax")).toBe("clients · acme · tax");
    });

    it("does date and time arithmetic by calendar, never by parsing text", () => {
        expect(dayHeading("2026-11-26")).toBe("Thu 26 Nov");
        expect(addMinutes("2026-11-25T22:30:00", 240)).toBe("2026-11-26T02:30");
    });
});

describe("UNIT the running figure (time.running-shows)", () => {
    // Ledgeline Timer's menu bar counts by the same rule, and its Rust tests
    // carry this same table: keep the two in step.
    //
    // Columns: what the figure counts; the running account's banked seconds
    // today; all banked seconds today; the running stretch's seconds; what
    // the figure reads.
    const CASES: [RunningShows, number, number, number, string][] = [
        // Only this stretch: its minutes reached, never rounded up.
        ["session", 0, 0, 0, "0m"],
        ["session", 0, 0, 59, "0m"],
        ["session", 0, 0, 60, "1m"],
        ["session", 1500, 4500, 725, "12m"],
        ["session", 0, 0, 3600 + 22 * 60 + 9, "1h 22m"],
        ["session", 0, 0, 25 * 3600, "25h 00m"],
        ["session", 0, 0, -5, "0m"],
        // The running account's time today: its banked minutes as its slot shows them, plus the stretch's.
        ["account", 0, 0, 0, "0m"],
        ["account", 1500, 4500, 0, "25m"],
        ["account", 1500, 4500, 59, "25m"],
        ["account", 1500, 4500, 60, "26m"],
        ["account", 89, 89, 0, "1m"],
        ["account", 90, 90, 0, "2m"],
        ["account", 29, 29, 30, "0m"],
        ["account", 3300, 3300, 300, "1h 00m"],
        ["account", 3600, 4500, 300, "1h 05m"],
        ["account", 3600, 4500, 3600 + 22 * 60 + 9, "2h 22m"],
        // All of today's time: all the banked minutes, rounded once, plus the stretch's.
        ["day", 0, 0, 0, "0m"],
        ["day", 1500, 4500, 0, "1h 15m"],
        ["day", 1500, 4500, 125, "1h 17m"],
        ["day", 1500, 4919, 0, "1h 22m"],
        ["day", 0, 29, 59, "0m"],
        ["day", 0, 36_000, 0, "10h 00m"],
        ["day", 0, 0, 3600 + 22 * 60 + 9, "1h 22m"],
    ];

    it.each(CASES)("%s, %s s on the account and %s s today banked, running %s s: %s", (shows, account, day, stretch, shown) => {
        expect(elapsedText(runningSeconds(shows, stretch, {account, day}))).toBe(shown);
        expect(runningSeconds(shows, stretch, {account, day}) % 60).toBe(0);
    });
});

describe("UNIT time key hints (K)", () => {
    it("says ⌥⌘N on macOS and Ctrl+Shift+N elsewhere", () => {
        expect(slotHint(2, true)).toBe("⌥⌘2");
        expect(slotHint(0, false)).toBe("Ctrl+Shift+0");
        expect(stopHint(true)).toBe("⌥⌘.");
        expect(stopHint(false)).toBe("Ctrl+Shift+.");
    });
});

describe("UNIT the day card", () => {
    const state = trackState();
    const lines = [
        {account: "clients:acme:advisory", seconds: 3600, note: "call with Fred"},
        {account: "clients:acme:advisory", seconds: 600, note: "email"},
        {account: "internal:admin", seconds: 900, note: ""},
        {account: "internal:training", seconds: 0, note: ""},
    ];

    it("totals each account with its notes, the running timer added, labels from the slots", () => {
        const rows = dayCardRows(lines, state.slots, {account: "internal:sales", label: "Internal · sales", seconds: 1200});
        expect(rows).toEqual([
            {account: "clients:acme:advisory", label: "Acme Corp · advisory", seconds: 4200, notes: ["call with Fred", "email"]},
            {account: "internal:admin", label: "Internal · admin", seconds: 900, notes: []},
            {account: "internal:sales", label: "Internal · sales", seconds: 1200, notes: []},
        ]);
    });

    it("copies as aligned text, headed by the day, the person and the total", () => {
        const text = dayCardText("2026-11-26", dayCardRows(lines, state.slots, null), "pat");
        expect(text.split("\n")).toEqual([
            "Thu 26 Nov · pat · 1h 25m",
            "",
            "Acme Corp · advisory   1h 10m  call with Fred; email",
            "Internal · admin          15m",
        ]);
    });
});

describe("UNIT the optimistic toggle", () => {
    const at = new Date(2026, 10, 26, 15, 0, 0).getTime();

    it("starts a stopped slot now", () => {
        const next = optimisticToggle(trackState(), {slot: 3}, 0, at);
        expect(next?.running).toMatchObject({account: "clients:globex:audit", slot: 3, since: "2026-11-26T15:00:00"});
        expect(next?.slots.find((s) => s.key === 3)?.running).toBe(true);
    });

    it("switching banks the running one's rounded minutes into its slot", () => {
        const before = running(trackState(), 2, 600);
        const next = optimisticToggle(before, {slot: 4}, 610, at);
        expect(next?.running?.slot).toBe(4);
        const two = next?.slots.find((s) => s.key === 2);
        expect(two).toMatchObject({running: false});
        expect(two?.today.seconds).toBe(3600 + 600);
        expect(next?.banked_today.seconds).toBe(4500 + 600);
        expect(next?.last).toMatchObject({account: "clients:acme:advisory", slot: 2});
    });

    it("pressing the running slot stops it", () => {
        const next = optimisticToggle(running(trackState(), 2, 0), {slot: 2}, 125, at);
        expect(next?.running).toBeNull();
        expect(next?.slots.find((s) => s.key === 2)?.today.seconds).toBe(3600 + 120);
    });

    it("an account by name starts with its label, slotless", () => {
        const next = optimisticToggle(trackState(), {account: "internal:sales", label: "Internal · sales"}, 0, at);
        expect(next?.running).toMatchObject({account: "internal:sales", label: "Internal · sales", slot: null});
        // Its time already today isn't known here: unknown, never a made-up 0m, until the server answers.
        expect(next?.running?.banked_today).toBeNull();
        // A slot's is: what it shows.
        expect(optimisticToggle(trackState(), {slot: 2}, 0, at)?.running?.banked_today?.seconds).toBe(3600);
    });

    it("predicts nothing for an empty slot", () => {
        expect(optimisticToggle(trackState(), {slot: 7}, 0, at)).toBeNull();
    });

    it("a stop banks the time; a discard banks none", () => {
        const before = running(trackState(), 2, 0);
        expect(optimisticStop(before, 300).banked_today.seconds).toBe(4800);
        expect(optimisticStop(before, 300, true).banked_today.seconds).toBe(4500);
        expect(optimisticStop(before, 300, true).running).toBeNull();
    });
});

describe("UNIT time slot names", () => {
    it("names a slot, or what an empty one is for, and reads it out with today's total", () => {
        const state = running(trackState(), 2, 600);
        const [one, two, , four, five, , seven] = state.slots;
        const other = state.slots[9];
        expect([slotName(two), slotName(five), slotName(seven), slotName(other)]).toEqual(["Acme Corp · advisory", "Empty pin", "Empty", "Other…"]);
        expect(slotSeconds(two, 600)).toBe(4200);
        expect(slotSeconds(four, 600)).toBe(900);
        // A running slot keeps the minute it showed when stopped (23m 40s reads 24m), then counts the timer's.
        const odd = {...two, today: {...two.today, seconds: 23 * 60 + 40}};
        expect(durationText(slotSeconds({...odd, running: false}, 0))).toBe("24m");
        expect(elapsedText(slotSeconds(odd, 0))).toBe("24m");
        expect(elapsedText(slotSeconds(odd, 60))).toBe("25m");
        expect(slotAria(two, slotSeconds(two, 600))).toBe("Slot 2: Acme Corp · advisory, running, 1h 10m today");
        expect(slotAria(one, 0)).toBe("Slot 1: Acme Corp · tax return, stopped, nothing today");
        expect(slotAria(five, 0)).toBe("Slot 5: empty, choose an account to pin");
        expect(slotAria(other, 0)).toBe("Slot 0: choose an account");
    });

    it("titles slot 0 Other… always, the account it remembers beside it", () => {
        const plain = trackState().slots;
        const remembering = withOther().slots;
        expect([slotTitle(plain[1]), slotTitle(plain[4]), slotTitle(plain[9]), slotTitle(remembering[9])]).toEqual([
            "Acme Corp · advisory",
            "Empty pin",
            "Other…",
            "Other…",
        ]);
        expect([rememberedOf(plain[1]), rememberedOf(plain[9]), rememberedOf(remembering[9])]).toEqual([null, null, "Initech · discovery"]);
        expect(slotName(remembering[9])).toBe("Initech · discovery");
        expect(slotAria(remembering[9], 1200)).toBe("Slot 0: choose an account (Initech · discovery, stopped, 20m today)");
    });
});
