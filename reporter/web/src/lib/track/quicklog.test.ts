import {describe, expect, it} from "vitest";
import {
    answerAsk,
    dayLabel,
    favouriteOf,
    isPinEvent,
    pinnedOf,
    sameFavourite,
    signature,
    slotLabel,
    slotOfEvent,
    slotOfKeys,
    templateFavourite,
    togglePin,
} from "./quicklog";
import type {Favourite, Slot} from "./types";

const key = (over: Partial<KeyboardEventInit & {code: string}>) => ({
    key: "",
    code: "",
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    ...over,
});

const slot = (over: Partial<Slot>): Slot => ({
    key: 1,
    kind: "pinned",
    account: "fitness:run",
    from: null,
    commodity: "mi",
    journal: "main.journal",
    trackerKind: "sum",
    template: null,
    missing: false,
    ...over,
});

describe("slot keys", () => {
    it("read the digit of a binding", () => {
        expect(slotOfKeys("mod+alt+3")).toBe(3);
        expect(slotOfKeys("mod+alt+0")).toBe(0);
        expect(slotOfKeys("mod+3")).toBeNull();
        expect(slotOfKeys(undefined)).toBeNull();
    });

    it("read ⌘⌥digit on a Mac and Ctrl+Alt+digit elsewhere, whatever Option types", () => {
        // Option+1 types ¡ on a Mac: the physical key names the digit.
        expect(slotOfEvent(key({key: "¡", code: "Digit1", metaKey: true, altKey: true}), true)).toBe(1);
        expect(slotOfEvent(key({key: "º", code: "Digit0", metaKey: true, altKey: true}), true)).toBe(0);
        expect(slotOfEvent(key({key: "1", code: "Digit1", metaKey: true}), true)).toBeNull();
        expect(slotOfEvent(key({key: "4", code: "Digit4", ctrlKey: true, altKey: true}), false)).toBe(4);
    });

    it("read ⌘⌥P as the pin key", () => {
        expect(isPinEvent(key({key: "π", code: "KeyP", metaKey: true, altKey: true}), true)).toBe(true);
        expect(isPinEvent(key({key: "p", code: "KeyP", metaKey: true}), true)).toBe(false);
    });
});

describe("favourites", () => {
    const run: Favourite = {account: "fitness:run", from: null, commodity: "mi"};
    const coffee: Favourite = {account: "expenses:coffee", from: "assets:cash", commodity: "$"};

    it("label a tracker or a money pair", () => {
        expect(slotLabel(run)).toBe("fitness:run");
        expect(slotLabel(coffee)).toBe("assets:cash → expenses:coffee");
    });

    it("come from previews and from the pinned slots", () => {
        expect(
            favouriteOf({type: "tracker", journal: "j", tracker: "fitness:run", kind: "sum", unit: "mi", value: "3 mi", date: "2026-12-07", tags: [], note: ""})
        ).toEqual(run);
        expect(
            favouriteOf({
                type: "money",
                journal: "j",
                to: "expenses:coffee",
                from: "assets:cash",
                amount: "$5",
                commodity: "$",
                date: "2026-12-07",
                tags: [],
                note: "",
                text: "",
            })
        ).toEqual(coffee);
        expect(pinnedOf([slot({}), slot({key: 6, kind: "recent", account: "mood"})])).toEqual([run]);
    });

    it("pin at the end, unpin when pinned, and stop at five", () => {
        const pinned = togglePin([run], coffee);
        expect(pinned).toEqual({pinned: [run, coffee], said: "Pinned assets:cash → expenses:coffee as ⌘⌥2."});
        expect(togglePin([run, coffee], run)).toEqual({pinned: [coffee], said: "Unpinned fitness:run."});
        const five = ["a", "b", "c", "d", "e"].map((account) => ({account, from: null, commodity: null}));
        expect(togglePin(five, run)).toHaveProperty("error");
    });

    it("may be a template, by name (plan 59 F7)", () => {
        const lift = templateFavourite("Lift");
        expect(slotLabel(lift)).toBe("Lift (template)");
        expect(sameFavourite(lift, templateFavourite("Lift"))).toBe(true);
        expect(sameFavourite(lift, {account: "", from: null, commodity: null})).toBe(false);
        expect(pinnedOf([slot({template: "Lift", account: "", commodity: null, trackerKind: null}), slot({key: 2})])).toEqual([lift, run]);
        expect(togglePin([run], lift)).toEqual({pinned: [run, lift], said: "Pinned Lift (template) as ⌘⌥2."});
        expect(signature("", "", lift)).not.toBe(signature("", "", null));
    });
});

describe("the logger's line", () => {
    it("has a signature that changes with the line, the date and the pick", () => {
        const a = signature("cash $5 coffee", "", null);
        expect(signature(" cash $5 coffee ", "", null)).toBe(a);
        expect(signature("cash $5 coffee", "yesterday", null)).not.toBe(a);
        expect(signature("5", "", {account: "expenses:coffee", from: "assets:cash", commodity: "$"})).not.toBe(signature("5", "", null));
    });

    it("answers an ask by putting the account in for the word, and leaves the note", () => {
        expect(answerAsk("c $5 coffee ; c is cheap", "c", "assets:cash")).toBe("assets:cash $5 coffee ; c is cheap");
        expect(answerAsk("cash  $5 cof", "cof", "expenses:coffee")).toBe("cash  $5 expenses:coffee");
        expect(answerAsk("cash $5", "zzz", "x")).toBe("cash $5");
    });

    it("names the chip's day", () => {
        expect(dayLabel("2026-12-07", "2026-12-07", "2026-12-06")).toBe("Today");
        expect(dayLabel("2026-12-06", "2026-12-07", "2026-12-06")).toBe("Yesterday");
        expect(dayLabel("2026-12-03", "2026-12-07", "2026-12-06")).toMatch(/3/);
    });
});
