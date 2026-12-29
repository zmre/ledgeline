// Metrics cards for one account tracked in two journals are two cards: the
// typed value, chosen chips and busy state are each card's own.
import {beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "./api.js";
import {cardKey, TrackStore} from "./store.svelte.js";
import type {EntryData, Logged, Tracker, TrackList} from "./types.js";

vi.mock("./api.js", async (original) => ({
    ...(await original<typeof api>()),
    fetchTrackers: vi.fn(),
    logEntry: vi.fn(),
    undoEntry: vi.fn(),
    declareCommodity: vi.fn(),
    fetchEntryData: vi.fn(),
    fetchSlots: vi.fn(),
}));

const tracker = (journal: string): Tracker => ({
    journal,
    account: "health:weight",
    leaf: "weight",
    kind: "level",
    unit: "kg",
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
    card: null,
    entries: 0,
});

const home = tracker("home.journal");
const work = tracker("work.journal");
const logged: Logged = {account: "health:weight", file: "home.journal", why: "", text: "", moved: 0, undeclaredCommodity: null, undo: null, date: "2026-12-08"};

let store: TrackStore;
beforeEach(() => {
    vi.mocked(api.logEntry).mockReset();
    vi.mocked(api.fetchTrackers).mockResolvedValue({
        journals: ["home.journal", "work.journal"],
        today: "2026-12-08",
        autoSort: false,
        trackers: [home, work],
        warnings: [],
    } satisfies TrackList);
    store = new TrackStore();
    store.today = () => "2026-12-08";
});

describe("per-card state", () => {
    it("keys typed values, chips and busy by journal and account", async () => {
        store.typed = {[cardKey(home)]: "80", [cardKey(work)]: "81"};
        store.chosen = {[cardKey(home)]: {mood: "good"}};
        let finish!: (value: Logged) => void;
        vi.mocked(api.logEntry).mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));

        const done = store.logTyped(home);
        expect(store.busy[cardKey(home)]).toBe(true);
        expect(store.busy[cardKey(work)]).toBeUndefined();
        expect(vi.mocked(api.logEntry).mock.calls[0][0]).toMatchObject({journal: "home.journal", value: "80", tags: [{name: "mood", value: "good"}]});

        finish(logged);
        await done;
        expect(store.typed[cardKey(home)]).toBe("");
        expect(store.typed[cardKey(work)]).toBe("81");
        expect(store.busy[cardKey(home)]).toBe(false);
    });

    it("writes once while a card's log is still in flight", async () => {
        let finish!: (value: Logged) => void;
        vi.mocked(api.logEntry).mockReturnValueOnce(new Promise((resolve) => (finish = resolve)));

        const first = store.log(home, undefined);
        expect(await store.log(home, undefined)).toBe(false);
        expect(vi.mocked(api.logEntry)).toHaveBeenCalledTimes(1);

        finish(logged);
        expect(await first).toBe(true);
    });

    it("logs the other journal's card with its own value and no chips", async () => {
        store.typed = {[cardKey(home)]: "80", [cardKey(work)]: "81"};
        store.chosen = {[cardKey(home)]: {mood: "good"}};
        vi.mocked(api.logEntry).mockResolvedValueOnce(logged);
        await store.logTyped(work);
        expect(vi.mocked(api.logEntry).mock.calls[0][0]).toMatchObject({journal: "work.journal", value: "81", tags: []});
        expect(store.typed[cardKey(home)]).toBe("80");
    });
});

describe("the cards' order", () => {
    const names = (): string[] => store.shown.map((t) => t.journal);
    const card = (last: string | null): Tracker["card"] => ({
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
    });
    const answer = (homeLast: string | null, workLast: string | null): void => {
        vi.mocked(api.fetchTrackers).mockResolvedValue({
            journals: ["home.journal", "work.journal"],
            today: "2026-12-08",
            autoSort: false,
            trackers: [
                {...home, card: card(homeLast)},
                {...work, card: card(workLast)},
            ],
            warnings: [],
        });
    };

    it("starts with the one logged last, and focuses it", async () => {
        answer("2026-12-01", "2026-12-07");
        await store.load(true);
        expect(names()).toEqual(["work.journal", "home.journal"]);
        expect(store.focused).toBe(cardKey(work));
    });

    it("stays put while logging, until Metrics is opened again or sorted", async () => {
        answer("2026-12-01", "2026-12-07");
        await store.load(true);
        answer("2026-12-08", "2026-12-07");
        await store.load();
        expect(names()).toEqual(["work.journal", "home.journal"]);
        store.settleOrder();
        expect(names()).toEqual(["home.journal", "work.journal"]);
        answer("2026-12-01", "2026-12-08");
        await store.load(true);
        expect(names()).toEqual(["work.journal", "home.journal"]);
    });

    it("settles by the newest list when an opening read is overtaken", async () => {
        answer("2026-12-01", "2026-12-07");
        await store.load(true);
        answer("2026-12-08", "2026-12-07");
        await Promise.all([store.load(true), store.load()]);
        expect(names()).toEqual(["home.journal", "work.journal"]);
    });
});

describe("undo", () => {
    beforeEach(() => {
        vi.mocked(api.undoEntry).mockReset();
        store.undos = [
            {token: "u1", label: "first"},
            {token: "u2", label: "second"},
        ];
    });

    it("keeps an entry whose undo failed, to try again", async () => {
        vi.mocked(api.undoEntry).mockRejectedValueOnce(new api.TrackRequestError("could not be written", 500));
        await store.undoLast();
        expect(store.undos.map((u) => u.token)).toEqual(["u1", "u2"]);
        await store.undoLast();
        expect(vi.mocked(api.undoEntry).mock.calls).toEqual([["u2"], ["u2"]]);
        expect(store.undos.map((u) => u.token)).toEqual(["u1"]);
    });

    it("forgets an entry that can't be undone any more", async () => {
        for (const status of [404, 409]) {
            store.undos = [{token: "u1", label: "first"}];
            vi.mocked(api.undoEntry).mockRejectedValueOnce(new api.TrackRequestError("no", status));
            await store.undoLast();
            expect(store.undos).toEqual([]);
        }
    });

    it("takes out two entries when asked twice at once", async () => {
        await Promise.all([store.undoLast(), store.undoLast()]);
        expect(vi.mocked(api.undoEntry).mock.calls).toEqual([["u2"], ["u1"]]);
        expect(store.undos).toEqual([]);
    });
});

// Opening another folder from inside Reporter kept the last folder's
// "trackers couldn't be read" (a /tmp folder with no journal) on Metrics.
describe("another folder", () => {
    const NO_JOURNAL = "no journal for this report: none was found under the folder";

    it("forgets the last folder's error, trackers and undo tokens", async () => {
        store.useFolder("/tmp/sample");
        vi.mocked(api.fetchTrackers).mockRejectedValueOnce(new Error(NO_JOURNAL));
        await store.load();
        expect(store.error).toBe(NO_JOURNAL);
        store.undos = [{token: "u1", label: "x"}];

        expect(store.useFolder("/books")).toBe(true);
        expect(store.error).toBeNull();
        expect(store.list).toBeNull();
        expect(store.undos).toEqual([]);
        await store.load();
        expect(store.trackers).toHaveLength(2);
    });

    it("keeps its state when the same folder is named again, or the first one is", async () => {
        expect(store.useFolder("/books")).toBe(false);
        await store.load();
        expect(store.useFolder("/books")).toBe(false);
        expect(store.trackers).toHaveLength(2);
    });

    it("drops a load that was still in flight for the last folder", async () => {
        store.useFolder("/tmp/sample");
        let fail!: (error: Error) => void;
        vi.mocked(api.fetchTrackers).mockReturnValueOnce(new Promise((_, reject) => (fail = reject)));
        const stale = store.load();
        store.useFolder("/books");
        await store.load();
        fail(new Error(NO_JOURNAL));
        await stale;
        expect(store.error).toBeNull();
        expect(store.trackers).toHaveLength(2);
    });

    it("reads again on a change after a failed read", async () => {
        vi.mocked(api.fetchTrackers).mockRejectedValueOnce(new Error(NO_JOURNAL));
        await store.load();
        expect(store.list).toBeNull();
        store.onChange(["main.journal"]);
        await vi.waitFor(() => expect(store.error).toBeNull());
        expect(store.trackers).toHaveLength(2);
    });
});

describe("what full entry suggests, when a journal changes", () => {
    const data = (account: string): EntryData => ({accounts: [{account, unit: null, journal: "home.journal"}], templates: []}) as unknown as EntryData;

    it("stays while a dialog is open, until the new list is in", async () => {
        store.entryData = data("a:old");
        store.quickOpen = true;
        let answer!: (value: EntryData) => void;
        vi.mocked(api.fetchEntryData).mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
        store.onChange(["home.journal"]);
        expect(store.entryData).toEqual(data("a:old"));
        answer(data("a:new"));
        await vi.waitFor(() => expect(store.entryData).toEqual(data("a:new")));
    });

    it("is read again by the next dialog when none is open", () => {
        vi.mocked(api.fetchEntryData).mockClear();
        store.entryData = data("a:old");
        store.onChange(["home.journal"]);
        expect(store.entryData).toBeNull();
        expect(api.fetchEntryData).not.toHaveBeenCalled();
    });

    it("is the newest list when two reads cross", async () => {
        const answers: ((value: EntryData) => void)[] = [];
        vi.mocked(api.fetchEntryData).mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
        const first = store.loadEntryData();
        const second = store.loadEntryData();
        answers[1](data("a:new"));
        await second;
        answers[0](data("a:old"));
        await first;
        expect(store.entryData).toEqual(data("a:new"));
    });
});
