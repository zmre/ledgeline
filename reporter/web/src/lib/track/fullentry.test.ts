import {describe, expect, it} from "vitest";
import {
    blankDraft,
    blankRow,
    defaultCommodity,
    draftFromPreview,
    draftFromTemplate,
    entryInput,
    insertRow,
    journalOf,
    matchTemplates,
    moveRow,
    nextHinted,
    parseTags,
    removeRow,
    tagsText,
    toggleTag,
    type EntryDraft,
} from "./fullentry";
import type {EntryAccount, Template} from "./types";

const accounts: EntryAccount[] = [
    {journal: "main.journal", account: "reading:books", unit: "book"},
    {journal: "main.journal", account: "reading:minutes", unit: "min"},
    {journal: "other.journal", account: "reading:books", unit: "volume"},
    {journal: "main.journal", account: "assets:cash", unit: null},
];

const lift: Template = {
    journal: "main.journal",
    name: "Lift",
    date: "2026-12-02",
    description: "Lift",
    tags: [{name: "session", value: "A"}],
    rows: [
        {account: "fitness:lift:squat:reps", amount: "15", commodity: "rep", level: false, real: false},
        {account: "fitness:lift:squat:volume", amount: "3375", commodity: "lb", level: false, real: false},
        {account: "fitness:lift:squat:weight", amount: "225", commodity: "lb", level: true, real: false},
    ],
    file: "lift.journal",
    line: 1,
    lastUsed: null,
};

const options = {date: "", today: "2026-12-07", log: false, accounts};

describe("full entry rows", () => {
    it("start in the account's unit, else its last commodity, per journal", () => {
        expect(defaultCommodity("reading:books", accounts)).toBe("book");
        expect(defaultCommodity("reading:books", accounts, "other.journal")).toBe("volume");
        expect(defaultCommodity("assets:cash", accounts)).toBe("");
        expect(defaultCommodity("nowhere", accounts)).toBe("");
    });

    it("move with alt+arrows, add after the row with mod+Enter, and keep one row", () => {
        const [a, b, c] = [blankRow(), blankRow(), blankRow()];
        expect(moveRow([a, b, c], 1, -1)).toEqual([b, a, c]);
        expect(moveRow([a, b, c], 2, 1)).toEqual([a, b, c]);
        const added = insertRow([a, b], 0);
        expect(added).toHaveLength(3);
        expect(added[0]).toBe(a);
        expect(added[2]).toBe(b);
        expect(insertRow([a], 9)[0]).toBe(a);
        expect(removeRow([a, b], 0)).toEqual([b]);
        const last = removeRow([a], 0);
        expect(last).toHaveLength(1);
        expect(last[0].id).not.toBe(a.id);
    });
});

describe("templates", () => {
    it("prefill the description, tags and rows, with empty amounts and their own as hints", () => {
        const draft = draftFromTemplate(lift);
        expect(draft.description).toBe("Lift");
        expect(draft.tags).toBe("session:A");
        expect(draft.template).toBe("Lift");
        expect(draft.journal).toBe("main.journal");
        expect(draft.rows.map((r) => [r.account, r.amount, r.hint, r.commodity, r.level])).toEqual([
            ["fitness:lift:squat:reps", "", "15", "rep", false],
            ["fitness:lift:squat:volume", "", "3375", "lb", false],
            ["fitness:lift:squat:weight", "", "225", "lb", true],
        ]);
    });

    it("let Tab walk the hinted amounts", () => {
        const rows = draftFromTemplate(lift).rows;
        expect(nextHinted(rows, 0)).toBe(1);
        expect(nextHinted(rows, 2)).toBeNull();
        expect(nextHinted([blankRow(), blankRow()], 0)).toBeNull();
    });

    it("are found by every word of the quick line", () => {
        const book = {...lift, name: "Book (audio)"};
        expect(matchTemplates("lif", [lift, book])).toEqual([lift]);
        expect(matchTemplates("BOOK aud ; a note", [lift, book])).toEqual([book]);
        expect(matchTemplates("  ", [lift, book])).toEqual([]);
    });
});

describe("the quick line, opened as a full entry", () => {
    it("becomes the tracker's row", () => {
        const draft = draftFromPreview({
            type: "tracker",
            journal: "main.journal",
            tracker: "fitness:run",
            kind: "sum",
            unit: "mi",
            value: "3.1 mi",
            date: "2026-12-07",
            tags: [{name: "type", value: "trail"}],
            note: "hill loop",
        });
        expect(draft.description).toBe("hill loop");
        expect(draft.tags).toBe("type:trail");
        expect(draft.rows.map((r) => [r.account, r.amount, r.commodity, r.level, r.real])).toEqual([["fitness:run", "3.1", "mi", false, false]]);
    });

    it("becomes the money pair's real rows, the paying one left to balance", () => {
        const draft = draftFromPreview({
            type: "money",
            journal: "main.journal",
            to: "expenses:coffee",
            from: "assets:cash",
            amount: "$4.50",
            commodity: "$",
            date: "2026-12-07",
            tags: [],
            note: "Corner cafe",
            text: "",
        });
        expect(draft.rows.map((r) => [r.account, r.amount, r.commodity, r.real])).toEqual([
            ["expenses:coffee", "4.50", "$", true],
            ["assets:cash", "", "", true],
        ]);
    });
});

describe("tags", () => {
    it("read name:value pairs split on commas, values with spaces", () => {
        expect(parseTags("author:Le Guin, format:audio,")).toEqual({
            tags: [
                {name: "author", value: "Le Guin"},
                {name: "format", value: "audio"},
            ],
        });
        expect(parseTags("")).toEqual({tags: []});
        expect(parseTags("no colon")).toHaveProperty("error");
        expect(parseTags("two words:x")).toHaveProperty("error");
        expect(tagsText([{name: "a", value: "1"}])).toBe("a:1");
    });

    it("toggle from a chip", () => {
        expect(toggleTag("", "format", "audio")).toBe("format:audio");
        expect(toggleTag("format:paper", "format", "audio")).toBe("format:audio");
        expect(toggleTag("a:1, format:audio", "format", "audio")).toBe("a:1");
    });
});

describe("the request", () => {
    const draft = (over: Partial<EntryDraft>): EntryDraft => ({...blankDraft(), ...over});

    it("leaves out empty rows and blanks, and names the journal and template", () => {
        const made = entryInput(
            draft({
                description: " Dune ",
                tags: "format:paper",
                rows: [
                    {...blankRow(), account: "reading:books", amount: "1", commodity: "book"},
                    blankRow(),
                    {...blankRow(), account: "reading:minutes", amount: " 540 ", commodity: "min", comment: "3x5"},
                ],
                template: "Book",
            }),
            {...options, date: "yesterday", log: true}
        );
        expect(made).toEqual({
            input: {
                description: "Dune",
                tags: [{name: "format", value: "paper"}],
                note: "",
                rows: [
                    {account: "reading:books", amount: "1", commodity: "book", level: false, real: false},
                    {account: "reading:minutes", amount: "540", commodity: "min", comment: "3x5", level: false, real: false},
                ],
                today: "2026-12-07",
                log: true,
                date: "yesterday",
                journal: "main.journal",
                template: "Book",
            },
        });
    });

    it("says what's missing before asking the server", () => {
        expect(entryInput(draft({}), options)).toEqual({error: "Give a row an account and an amount."});
        expect(entryInput(draft({tags: "oops"}), options)).toHaveProperty("error");
        const named = draft({rows: [{...blankRow(), account: "x", amount: "1"}], saveAs: true, saveName: " "});
        expect(entryInput(named, options)).toHaveProperty("error");
        const saved = entryInput({...named, saveName: "Lift"}, options);
        expect("input" in saved && saved.input.saveAs).toBe("Lift");
    });

    it("goes to the journal that knows the first row's account", () => {
        expect(journalOf(draft({rows: [{...blankRow(), account: "assets:cash"}]}), accounts)).toBe("main.journal");
        expect(journalOf(draft({rows: [{...blankRow(), account: "new:thing"}]}), accounts)).toBeNull();
        expect(journalOf(draft({journal: "other.journal"}), accounts)).toBe("other.journal");
    });
});
