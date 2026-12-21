// The tracker store: a toggle lights at once and the write follows; a
// refused write puts the state back with a message; a 409 the books moved
// under re-reads instead; an older answer never overwrites a newer press;
// the live clock; the guard's Keep all; pins and the person saved to
// ui-prefs.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {EditorApiError} from "#lib/editorApi.js";
import {answer, fakeApi, qty, running, trackState} from "./fixtures.js";
import {Tracker} from "./tracker.svelte.js";

/** A promise and its resolvers, to hold a request open. */
function held<T>(): {promise: Promise<T>; resolve: (value: T) => void; reject: (error: unknown) => void} {
    let resolve!: (value: T) => void;
    let reject!: (error: unknown) => void;
    const promise = new Promise<T>((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return {promise, resolve, reject};
}

async function loaded(api = fakeApi(), clock = () => 1_000_000): Promise<Tracker> {
    const tracker = new Tracker(api, clock);
    await tracker.refresh();
    return tracker;
}

describe("COMPONENT the tracker store", () => {
    it("lights the slot before the write answers, then adopts the answer", async () => {
        const api = fakeApi();
        const write = held<ReturnType<typeof answer>>();
        api.toggle.mockReturnValueOnce(write.promise);
        const tracker = await loaded(api);
        const done = tracker.toggle(2);
        expect(tracker.state?.running?.account).toBe("clients:acme:advisory");
        expect(tracker.slot(2)?.running).toBe(true);
        expect(api.toggle).not.toHaveBeenCalled();
        await Promise.resolve();
        expect(api.toggle).toHaveBeenCalledWith({slot: 2});
        write.resolve(answer(running(trackState(), 2, 3, "2026-11-26T15:00:00")));
        expect(await done).toBe(true);
        expect(tracker.state?.running?.since).toBe("2026-11-26T15:00:00");
    });

    it("puts the state back with a message when the write is refused", async () => {
        const api = fakeApi();
        api.toggle.mockRejectedValueOnce(new EditorApiError(422, "verify", "the file didn't read back as written"));
        const tracker = await loaded(api);
        expect(await tracker.toggle(3)).toBe(false);
        expect(tracker.state?.running).toBeNull();
        expect(tracker.message).toBe("The timer couldn't be switched. The file didn't read back as written");
    });

    it("re-reads the state when the books moved under the write", async () => {
        let current = trackState();
        const api = fakeApi(() => current);
        const tracker = await loaded(api);
        // Another machine started slot 4 meanwhile.
        current = running(trackState(), 4, 60);
        api.toggle.mockRejectedValueOnce(new EditorApiError(409, "external-change", "the time file changed on disk"));
        await tracker.toggle(3);
        expect(api.state).toHaveBeenCalledTimes(2);
        expect(tracker.state?.running?.slot).toBe(4);
        expect(tracker.message).toContain("changed on disk");
    });

    it("sends presses in order and keeps the latest press on screen", async () => {
        const api = fakeApi();
        const first = held<ReturnType<typeof answer>>();
        const second = held<ReturnType<typeof answer>>();
        api.toggle.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        const tracker = await loaded(api);
        const one = tracker.toggle(1);
        const three = tracker.toggle(3);
        expect(tracker.state?.running?.slot).toBe(3);
        first.resolve(answer(running(trackState(), 1)));
        await one;
        // Slot 1's answer is older than the press on 3: not shown.
        expect(tracker.state?.running?.slot).toBe(3);
        expect(api.toggle).toHaveBeenCalledTimes(2);
        second.resolve(answer(running(trackState(), 3, 0, "2026-11-26T15:00:01")));
        await three;
        expect(tracker.state?.running?.since).toBe("2026-11-26T15:00:01");
    });

    it("counts the running timer from when its state arrived", async () => {
        let now = 1_000_000;
        const tracker = await loaded(
            fakeApi(() => running(trackState(), 2, 600)),
            () => now
        );
        expect(tracker.elapsed).toBe(600);
        now += 5_000;
        tracker.tick();
        expect(tracker.elapsed).toBe(600);
        now += 55_000;
        tracker.tick();
        expect(tracker.elapsed).toBe(660);
        expect(tracker.todaySeconds).toBe(4500 + 660);
    });

    it("counts the running figure as Settings chooses: the account's time today unless told otherwise", async () => {
        // Slot 2 banked 1h today, all of today 1h 15m; the timer has run 10m 30s.
        const tracker = await loaded(fakeApi(() => running(trackState(), 2, 630)));
        expect(tracker.runningShows).toBe("account");
        expect(tracker.runningFigure).toBe(70 * 60);
        expect(tracker.runningText).toBe("1h 10m");
        tracker.runningShows = "day";
        expect(tracker.runningText).toBe("1h 25m");
        tracker.runningShows = "session";
        expect(tracker.runningText).toBe("10m");
    });

    it("counts a slotless running account from the server's banked time, and nothing while nothing runs", async () => {
        const state = running(trackState(), 2, 630);
        const slotless = {
            ...state,
            running: state.running && {...state.running, account: "internal:training", slot: null, banked_today: qty(25 * 60)},
            slots: trackState().slots,
        };
        const tracker = await loaded(fakeApi(() => slotless));
        // 25m banked today on an account no slot holds, plus a 10m 30s stretch.
        expect(tracker.runningText).toBe("35m");
        const idle = await loaded(fakeApi(() => trackState()));
        expect(idle.runningFigure).toBe(0);
    });

    it("picks up a stopped account's banked minutes when it starts again", async () => {
        let now = 1_000_000;
        const api = fakeApi(() => running(trackState(), 3, 0));
        api.stop.mockReturnValueOnce(held<ReturnType<typeof answer>>().promise);
        api.toggle.mockReturnValueOnce(held<ReturnType<typeof answer>>().promise);
        const tracker = await loaded(api, () => now);
        now += 12 * 60_000 + 40_000;
        tracker.tick();
        expect(tracker.runningText).toBe("12m");
        void tracker.stop();
        // 12m 40s banks as 13m; starting slot 3 again shows them at once.
        void tracker.toggle(3);
        expect(tracker.state?.running?.account).toBe("clients:globex:audit");
        expect(tracker.runningText).toBe("13m");
    });

    describe("the clock", () => {
        beforeEach(() => vi.useFakeTimers({now: 1_000_000}));
        afterEach(() => vi.useRealTimers());

        it("turns the running figure over as the stretch reaches each minute, in every choice", async () => {
            const tracker = await loaded(
                fakeApi(() => running(trackState(), 2, 600 + 45)),
                () => Date.now()
            );
            const stopClock = tracker.startClock();
            const figures = (): string[] =>
                (["account", "day", "session"] as const).map((shows) => {
                    tracker.runningShows = shows;
                    return tracker.runningText;
                });
            expect(figures()).toEqual(["1h 10m", "1h 25m", "10m"]);
            await vi.advanceTimersByTimeAsync(14_999);
            expect(figures()).toEqual(["1h 10m", "1h 25m", "10m"]);
            await vi.advanceTimersByTimeAsync(1);
            expect(figures()).toEqual(["1h 11m", "1h 26m", "11m"]);
            stopClock();
        });

        it("ticks as the running timer reaches each minute, not each second", async () => {
            const tracker = await loaded(
                fakeApi(() => running(trackState(), 2, 600 + 45)),
                () => Date.now()
            );
            const stopClock = tracker.startClock();
            expect(tracker.elapsed).toBe(600);
            expect(vi.getTimerCount()).toBe(1);
            await vi.advanceTimersByTimeAsync(14_999);
            expect(tracker.now).toBe(1_000_000);
            await vi.advanceTimersByTimeAsync(1);
            expect(tracker.elapsed).toBe(660);
            await vi.advanceTimersByTimeAsync(59_999);
            expect(tracker.elapsed).toBe(660);
            await vi.advanceTimersByTimeAsync(1);
            expect(tracker.elapsed).toBe(720);
            stopClock();
            expect(vi.getTimerCount()).toBe(0);
        });

        it("starts a new timer's minutes from its own start", async () => {
            const api = fakeApi(() => running(trackState(), 2, 600 + 45));
            api.toggle.mockResolvedValueOnce(answer(running(trackState(), 3, 0, "2026-11-26T15:00:00")));
            const tracker = await loaded(api, () => Date.now());
            const stopClock = tracker.startClock();
            await vi.advanceTimersByTimeAsync(5_000);
            await tracker.toggle(3);
            expect(tracker.state?.running?.account).toBe("clients:globex:audit");
            await vi.advanceTimersByTimeAsync(59_999);
            expect(tracker.elapsed).toBe(0);
            await vi.advanceTimersByTimeAsync(1);
            expect(tracker.elapsed).toBe(60);
            stopClock();
        });

        it("doesn't tick while nothing runs", async () => {
            const tracker = await loaded(fakeApi(), () => Date.now());
            const stopClock = tracker.startClock();
            expect(vi.getTimerCount()).toBe(0);
            stopClock();
        });

        it("banks the time up to the press, not up to the last tick", async () => {
            const api = fakeApi(() => running(trackState(), 2, 600 + 45));
            api.stop.mockReturnValueOnce(held<ReturnType<typeof answer>>().promise);
            const tracker = await loaded(api, () => Date.now());
            await vi.advanceTimersByTimeAsync(20_000);
            expect(tracker.elapsed).toBe(600);
            void tracker.stop();
            expect(tracker.state?.banked_today.seconds).toBe(4500 + 11 * 60);
        });
    });

    describe("past midnight", () => {
        // 23:58:30 local on the fixture's day; slot 2 has run 10m, on 1h banked today.
        beforeEach(() => vi.useFakeTimers({now: new Date(2026, 10, 26, 23, 58, 30).getTime()}));
        afterEach(() => vi.useRealTimers());

        /** The fixture's state on the next day: nothing banked yet, slot 2 still running since yesterday. */
        const nextDay = (seconds: number) =>
            running(trackState({today: "2026-11-27", banked_today: qty(0), slots: trackState().slots.map((s) => ({...s, today: qty(0)}))}), 2, seconds);

        it("reads the state again once the local date moves on, so yesterday's time stops counting", async () => {
            let current = running(trackState(), 2, 600);
            const api = fakeApi(() => current);
            const tracker = await loaded(api, () => Date.now());
            const stopClock = tracker.startClock();
            expect(tracker.runningText).toBe("1h 10m");
            current = nextDay(12 * 60);
            // 23:59:30: still the same day, no read.
            await vi.advanceTimersByTimeAsync(60_000);
            expect(api.state).toHaveBeenCalledTimes(1);
            expect(tracker.runningText).toBe("1h 11m");
            // 00:00:30: a new day, read once.
            await vi.advanceTimersByTimeAsync(60_000);
            await vi.waitFor(() => expect(api.state).toHaveBeenCalledTimes(2));
            expect(tracker.state?.today).toBe("2026-11-27");
            expect(tracker.runningText).toBe("12m");
            await vi.advanceTimersByTimeAsync(60_000);
            expect(api.state).toHaveBeenCalledTimes(2);
            stopClock();
        });

        it("tries again on the next tick when that read fails", async () => {
            const api = fakeApi(() => running(trackState(), 2, 600));
            const tracker = await loaded(api, () => Date.now());
            const stopClock = tracker.startClock();
            api.state.mockRejectedValueOnce(new Error("offline")).mockImplementation(async () => nextDay(13 * 60));
            await vi.advanceTimersByTimeAsync(2 * 60_000);
            await vi.waitFor(() => expect(tracker.refreshError).not.toBeNull());
            await vi.advanceTimersByTimeAsync(60_000);
            await vi.waitFor(() => expect(tracker.state?.today).toBe("2026-11-27"));
            expect(api.state).toHaveBeenCalledTimes(3);
            stopClock();
        });
    });

    describe("a figure not known yet", () => {
        it("reads … until Settings' choice is known", async () => {
            const tracker = await loaded(fakeApi(() => running(trackState(), 2, 630)));
            tracker.runningShows = null;
            expect(tracker.runningFigure).toBeNull();
            expect(tracker.runningText).toBe("…");
            tracker.runningShows = "session";
            expect(tracker.runningText).toBe("10m");
        });

        it("reads … for an account no slot holds between the press and the answer, never 0m", async () => {
            const api = fakeApi();
            const write = held<ReturnType<typeof answer>>();
            api.toggle.mockReturnValueOnce(write.promise);
            const tracker = await loaded(api);
            const done = tracker.toggleAccount("internal:training", "Internal · training");
            expect(tracker.state?.running?.account).toBe("internal:training");
            expect(tracker.runningText).toBe("…");
            // What doesn't need the account's time is known at once.
            tracker.runningShows = "session";
            expect(tracker.runningText).toBe("0m");
            tracker.runningShows = "day";
            expect(tracker.runningText).toBe("1h 15m");
            tracker.runningShows = "account";
            const state = running(trackState(), 2, 0, "2026-11-26T15:00:00");
            write.resolve(
                answer({
                    ...state,
                    slots: trackState().slots,
                    running: state.running && {...state.running, account: "internal:training", slot: null, banked_today: qty(40 * 60)},
                })
            );
            await done;
            expect(tracker.runningText).toBe("40m");
        });
    });

    it("stops (or discards, or stops at a time) through the stop route", async () => {
        const api = fakeApi(() => running(trackState(), 2, 600));
        const tracker = await loaded(api);
        api.state.mockImplementation(async () => trackState());
        api.stop.mockResolvedValue(answer(trackState()));
        await tracker.stop({discard: true});
        expect(api.stop).toHaveBeenLastCalledWith({discard: true});
        // Nothing runs now: a second stop asks nothing.
        expect(await tracker.stop()).toBe(false);
        expect(api.stop).toHaveBeenCalledTimes(1);
    });

    it("asks the guard once per timer: Keep all quiets it", async () => {
        const guarded = {
            ...running(trackState(), 2, 5 * 3600),
            guard: {age: {seconds: 18000, hours: "5", text: "5h"}, previous_day: false, threshold_minutes: 240, last_activity: null},
        };
        const tracker = await loaded(fakeApi(() => guarded));
        expect(tracker.guard?.threshold_minutes).toBe(240);
        tracker.keepRunning();
        expect(tracker.guard).toBeNull();
    });

    it("saves a pin in its place among five, trailing empties left off", async () => {
        const api = fakeApi();
        const tracker = await loaded(api);
        await tracker.savePin(4, "internal:sales");
        expect(api.savePrefs).toHaveBeenLastCalledWith({
            pinned: ["clients:acme:tax-return", "clients:acme:advisory", "clients:globex:audit", "internal:admin", "internal:sales"],
        });
        await tracker.savePin(3, "");
        expect(api.savePrefs).toHaveBeenLastCalledWith({pinned: ["clients:acme:tax-return", "clients:acme:advisory", "clients:globex:audit"]});
    });

    it("saves the person, or none", async () => {
        const api = fakeApi();
        const tracker = await loaded(api);
        await tracker.savePerson("  sam ");
        expect(api.savePrefs).toHaveBeenLastCalledWith({person: "sam"});
        await tracker.savePerson("");
        expect(api.savePrefs).toHaveBeenLastCalledWith({person: null});
    });

    it("says why when the first read fails, and keeps what it has after", async () => {
        const api = fakeApi();
        api.state.mockRejectedValueOnce(new Error("no books are open"));
        const tracker = new Tracker(api);
        await tracker.refresh();
        expect(tracker.loadError).toBe("No books are open");
        await tracker.refresh();
        expect(tracker.loadError).toBeNull();
        const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
        api.state.mockRejectedValueOnce(new Error("gone"));
        await tracker.refresh();
        expect(tracker.state).not.toBeNull();
        warn.mockRestore();
    });
});
