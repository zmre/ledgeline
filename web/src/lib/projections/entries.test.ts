import {describe, expect, it} from "vitest";
import {dec} from "#lib/domain/money.js";
import {classesOf} from "#lib/domain/accountClassFixtures.js";
import {
    addEntry,
    addStep,
    attachedDisplay,
    attachedText,
    copyEntry,
    duplicateAsAlternative,
    duplicateEntry,
    entriesOf,
    entryAccounts,
    entryCoversAccounts,
    entryMatches,
    entryVisible,
    filterCounts,
    insertEntry,
    mergeSteps,
    moveEntry,
    moveEntryBy,
    nearestCoveredAncestor,
    removeEntry,
    setAttached,
    setComment,
    setDisabled,
    splitBlock,
    stepProblem,
    toggleDisabled,
} from "./entries";
import {blankEvent, emptyScenario, scenarioToWire} from "./scenarioModel";
import type {ForecastDefaults, LayoutItem, Scenario, ScenarioLine, UnusualAmount} from "./types";

const DECLARED = classesOf(["income", "revenue"], ["expenses", "expense"], ["assets", "asset"]);

const defaults = (lines: [string, string][] = [], events: [string, string][] = []): ForecastDefaults => ({
    cash: "assets:checking",
    gains: "equity:unrealized gains",
    lines: new Map(lines),
    events: new Map(events),
});

function line(overrides: Partial<ScenarioLine> = {}): ScenarioLine {
    return {
        id: "rent",
        group: "rule:0",
        role: "flow",
        account: "expenses:rent",
        amount: {commodity: "$", quantity: dec(420000, 2), precision: 2},
        period: {raw: "monthly", simple: "monthly", base: null, from: null, to: null},
        growth: null,
        opening: null,
        note: "rent",
        counter: "assets:checking",
        gains: null,
        source: "journal",
        comment: "",
        ruleComment: "",
        ...overrides,
    };
}

const item = (kind: LayoutItem["kind"], key: string, overrides: Partial<LayoutItem> = {}): LayoutItem => ({
    kind,
    key,
    origin: null,
    disabled: false,
    attached: "",
    raw: "",
    ...overrides,
});

/** A file as read: a section, a salary rule with an attached comment, a disabled alternative, a step pair, a one-off, an `=` rule, a note and file text. */
function file(): Scenario {
    const monthly = (from: string | null, to: string | null) => ({
        raw: `monthly${from === null ? "" : ` from ${from}`}${to === null ? "" : ` to ${to}`}`,
        simple: "monthly" as const,
        base: null,
        from,
        to,
    });
    return {
        ...emptyScenario(),
        lines: [
            line({
                id: "rule:0:0",
                group: "rule:0",
                account: "income:salary",
                amount: {commodity: "$", quantity: dec(-600000, 2), precision: 2},
                note: "salary",
            }),
            line({id: "rule:0:1", group: "rule:0", account: "expenses:rent", note: "salary"}),
            line({id: "off:0:0", group: "off:0", account: "income:acme", amount: {commodity: "$", quantity: dec(-4000000, 2), precision: 2}, note: "acme"}),
            line({id: "payroll", group: "rule:1", account: "expenses:payroll", period: monthly(null, "2027-02-01"), note: "payroll"}),
            line({id: "payroll", group: "rule:2", account: "expenses:payroll", period: monthly("2027-02-01", null), note: "payroll"}),
        ],
        events: [
            {
                ...blankEvent("rule:3", "2027-03-01", "$"),
                description: "Series A",
                postings: [{account: "assets:checking", amount: {commodity: "$", quantity: dec(2000000, 0), precision: 0}, comment: ""}],
            },
        ],
        autoRules: [{raw: "= expenses:rent\n    (x)  *0.1\n", query: "expenses:rent", unsupported: null, form: null, block: 0, key: "auto:0"}],
        comments: [
            {key: "comment:0", style: "section", raw: ";;;;;;\n;; Income\n", text: "Income"},
            {key: "comment:1", style: "note", raw: "; Assumes no rises.\n", text: "Assumes no rises."},
        ],
        fixed: [{key: "fixed:0", raw: "account equity:x  ; type: E\n"}],
        layout: [
            item("fixed", "fixed:0", {origin: 0}),
            item("comment", "comment:0", {origin: 1}),
            item("rule", "rule:0", {origin: 2, attached: "; Paid monthly.\n"}),
            item("rule", "off:0", {origin: 3, disabled: true}),
            item("rule", "rule:1", {origin: 4}),
            item("rule", "rule:2", {origin: 5}),
            item("comment", "comment:1", {origin: 6}),
            item("event", "rule:3", {origin: 7}),
            item("auto", "auto:0", {origin: 8}),
        ],
    };
}

const keys = (scenario: Scenario): string[] => scenario.layout.map((candidate) => candidate.key);

describe("UNIT entries — the file's pieces as a list", () => {
    it("lists every piece in FILE order, each kind as itself", () => {
        const entries = entriesOf(file(), DECLARED);
        expect(entries.map((entry) => [entry.kind, entry.key])).toEqual([
            ["fixed", "fixed:0"],
            ["comment", "comment:0"],
            ["rule", "rule:0"],
            ["rule", "off:0"],
            ["rule", "rule:1"],
            ["rule", "rule:2"],
            ["comment", "comment:1"],
            ["event", "rule:3"],
            ["auto", "auto:0"],
        ]);
    });

    it("types a rule by EVERY account it posts to, its counter-account included, in a fixed order", () => {
        const [, , salary, acme] = entriesOf(file(), DECLARED);
        expect(salary.types).toEqual(["income", "expense", "asset"]);
        expect(acme.types).toEqual(["income", "asset"]);
        expect(acme.disabled).toBe(true);
        // The header keeps only the entry's kind: no section read off a posting.
        expect(salary.badges).toEqual([]);
    });

    it("a deferred-revenue rule is income AND a liability, whichever posting comes first (2026-10-29)", () => {
        const deferred = {
            ...emptyScenario(),
            lines: [
                line({id: "d0", account: "liabilities:deferred-revenue", counter: null}),
                line({id: "d1", account: "income:sales", amount: {commodity: "$", quantity: dec(-420000, 2), precision: 2}, counter: null}),
            ],
        };
        const [entry] = entriesOf(deferred, DECLARED);
        expect(entry.types).toEqual(["income", "liability"]);
        expect(entryMatches(entry, "income")).toBe(true);
        expect(entryMatches(entry, "liability")).toBe(true);
        expect(entryMatches(entry, "expense")).toBe(false);
    });

    it("a single-date rule badges as a one-off; an asset rule has no kind badge, only its account's type", () => {
        const dated = {...emptyScenario(), lines: [line({period: {raw: "2027-03-01", simple: null, base: null, from: null, to: null}})]};
        expect(entriesOf(dated, DECLARED)[0].badges).toEqual(["oneoff"]);
        const weird = {...emptyScenario(), lines: [line({period: {raw: "every weekday", simple: null, base: null, from: null, to: null}})]};
        expect(entriesOf(weird, DECLARED)[0].badges).toEqual([]);
        const asset = {...emptyScenario(), lines: [line({role: "asset", account: "assets:house", counter: null})]};
        expect(entriesOf(asset, DECLARED)[0]).toMatchObject({badges: [], types: ["asset"]});
    });

    it("finds a step change's segments by their shared posting id, in span order", () => {
        const entries = entriesOf(file(), DECLARED);
        const first = entries.find((entry) => entry.key === "rule:1");
        const second = entries.find((entry) => entry.key === "rule:2");
        expect(first?.kind === "rule" && first.step).toEqual({index: 1, of: 2, groups: ["rule:1", "rule:2"]});
        expect(second?.kind === "rule" && second.step).toEqual({index: 2, of: 2, groups: ["rule:1", "rule:2"]});
        expect(entries.find((entry) => entry.key === "rule:0")).toMatchObject({step: null});
    });

    it("names every entry uniquely, adding its position only where two would share a name", () => {
        const names = entriesOf(file(), DECLARED).map((entry) => entry.name);
        expect(names).toContain("salary");
        expect(names).toContain("payroll (entry 5)");
        expect(names).toContain("payroll (entry 6)");
        expect(names).toContain("section Income");
        expect(names).toContain("automatic posting = expenses:rent");
        expect(new Set(names).size).toBe(names.length);
    });

    it("derives a layout for a scenario that has none, and skips an item naming nothing", () => {
        const plain = {...emptyScenario(), lines: [line()]};
        expect(entriesOf(plain, DECLARED).map((entry) => entry.key)).toEqual(["rule:0"]);
        const stray = {...plain, layout: [item("rule", "rule:0"), item("event", "gone")]};
        expect(entriesOf(stray, DECLARED).map((entry) => entry.key)).toEqual(["rule:0"]);
    });

    it("reads an attached comment as display text, and an edited one as edited", () => {
        expect(attachedDisplay("; one\n;two\n# three\n")).toBe("one\ntwo\nthree");
        expect(attachedText(item("rule", "k", {attached: "; Paid.\n"}))).toBe("Paid.");
        expect(attachedText(item("rule", "k", {attached: "; Paid.\n", attachedText: "Paid late."}))).toBe("Paid late.");
    });
});

describe("UNIT entries — the counter-account line", () => {
    const capex = {
        ...emptyScenario(),
        lines: [
            line({id: "c0", account: "assets:checking", amount: {commodity: "$", quantity: dec(-300000, 2), precision: 2}, counter: null}),
            line({id: "c1", account: "assets:fixed:computers", amount: {commodity: "$", quantity: dec(300000, 2), precision: 2}, counter: null}),
        ],
    };
    const rent = {...emptyScenario(), lines: [line({counter: null})]};
    const counterOf = (scenario: Scenario, known: ForecastDefaults | null) => {
        const [entry] = entriesOf(scenario, DECLARED, known);
        return entry.kind === "rule" || entry.kind === "event" ? entry.counter : undefined;
    };

    it("a rule whose postings balance has no counter line, before a run and after (Patrick's capex rule)", () => {
        expect(counterOf(capex, null)).toBeNull();
        expect(counterOf(capex, defaults())).toBeNull();
    });

    it("a rule left to a counter shows the engine's default, greyed, and its type", () => {
        expect(counterOf(rent, defaults([["rule:0", "assets:savings"]]))).toEqual({account: "assets:savings", inferred: true});
        expect(entriesOf(rent, DECLARED, defaults([["rule:0", "liabilities:card"]]))[0].types).toEqual(["expense", "liability"]);
        // Before the first run the default is not known yet: the line says so, untyped.
        expect(counterOf(rent, null)).toEqual({account: null, inferred: true});
    });

    it("an enabled rule the engine ran and named no default for balances: no line", () => {
        expect(counterOf(rent, defaults())).toBeNull();
        // A turned-off rule is not in the run, so the engine's silence says nothing about it.
        const off = {...rent, layout: [item("rule", "rule:0", {disabled: true})]};
        expect(counterOf(off, defaults())).toEqual({account: null, inferred: true});
    });

    it("an explicit counter-account is always drawn, as written", () => {
        expect(counterOf({...emptyScenario(), lines: [line()]}, defaults())).toEqual({account: "assets:checking", inferred: false});
    });

    it("a one-off whose postings balance has no counter line; one that does not, its default", () => {
        const posting = (account: string, cents: number) => ({account, amount: {commodity: "$", quantity: dec(cents, 2), precision: 2}, comment: ""});
        const move = {...blankEvent("e", "2027-01-01", "$"), postings: [posting("assets:checking", 10000), posting("assets:savings", -10000)]};
        expect(counterOf({...emptyScenario(), events: [move]}, null)).toBeNull();
        const legal = {...move, postings: [posting("expenses:legal", 10000)]};
        expect(counterOf({...emptyScenario(), events: [legal]}, defaults([], [["e", "assets:savings"]]))).toEqual({
            account: "assets:savings",
            inferred: true,
        });
    });
});

describe("UNIT entries — filters", () => {
    it("counts each chip, headings only under All and Notes", () => {
        expect(filterCounts(entriesOf(file(), DECLARED))).toEqual({
            all: 9,
            unusual: 0,
            income: 2,
            expense: 3,
            asset: 5,
            cash: 0,
            liability: 0,
            equity: 0,
            gain: 0,
            conversion: 0,
            oneoff: 1,
            auto: 1,
            off: 1,
            notes: 2,
        });
    });

    it("tells cash from other assets, by the account's type", () => {
        const classes = classesOf(["income", "revenue"], ["expenses", "expense"], {name: "assets:checking", type: "cash"});
        const [, , salary] = entriesOf(file(), classes);
        expect(salary.types).toEqual(["income", "expense", "cash"]);
        expect(entryMatches(salary, "cash")).toBe(true);
        expect(entryMatches(salary, "asset")).toBe(false);
    });

    it("keeps section headings visible under every filter, so the context survives", () => {
        const entries = entriesOf(file(), DECLARED);
        const shown = entries.filter((entry) => entryVisible(entry, "oneoff")).map((entry) => entry.key);
        expect(shown).toEqual(["comment:0", "rule:3"]);
        const section = entries[1];
        expect(entryMatches(section, "oneoff")).toBe(false);
    });
});

describe("UNIT entries — the account filter", () => {
    const covered = (roots: string[]) =>
        entriesOf(file(), DECLARED)
            .filter((entry) => entryCoversAccounts(entry, new Set(roots)))
            .map((entry) => entry.key);

    it("keeps every entry with no account chosen", () => {
        expect(covered([])).toHaveLength(9);
    });

    it("keeps an entry posting anywhere under a chosen account, its counter-account included", () => {
        expect(covered(["income"])).toEqual(["rule:0", "off:0"]);
        // Every rule here balances against checking, the one-off posts to it.
        expect(covered(["assets:checking"])).toEqual(["rule:0", "off:0", "rule:1", "rule:2", "rule:3"]);
        // A rule the editor cannot read as a form names no account it can trust.
        expect(covered(["expenses:rent"])).toEqual(["rule:0"]);
    });

    it("finds an automatic posting by the account it follows and the accounts it posts to", () => {
        const form = {
            matchAccount: "expenses:rent",
            matchAnywhere: false,
            extraQuery: "",
            postings: [],
            counter: "liabilities:tax",
            comment: "",
            forecastOnly: true,
        };
        const scenario = {...file(), autoRules: file().autoRules.map((rule) => ({...rule, form}))};
        const keysFor = (root: string) =>
            entriesOf(scenario, DECLARED)
                .filter((entry) => entryCoversAccounts(entry, new Set([root])))
                .map((entry) => entry.key);
        expect(keysFor("expenses:rent")).toEqual(["rule:0", "auto:0"]);
        expect(keysFor("liabilities")).toEqual(["auto:0"]);
    });

    it("never widens to a parent: a rule on expenses:housing moves none of expenses:housing:rent's figures", () => {
        const scenario = {...emptyScenario(), lines: [line({account: "expenses:housing", counter: null})], layout: [item("rule", "rule:0")]};
        const entries = entriesOf(scenario, DECLARED);
        expect(entries.filter((entry) => entryCoversAccounts(entry, new Set(["expenses:housing:rent"])))).toEqual([]);
        expect(nearestCoveredAncestor(entries, "expenses:housing:rent")).toBe("expenses:housing");
        expect(nearestCoveredAncestor(entries, "income:salary")).toBeNull();
    });

    it("finds an inferred counter-account and an asset row's gains account too", () => {
        const scenario = {
            ...emptyScenario(),
            lines: [
                line({group: "rule:0", account: "expenses:food", counter: null}),
                line({id: "fund", group: "rule:1", role: "asset", account: "assets:fund", counter: null, gains: null}),
            ],
            layout: [item("rule", "rule:0"), item("rule", "rule:1")],
        };
        const withDefaults = entriesOf(scenario, DECLARED, defaults([["rule:0", "assets:checking"]]));
        expect(withDefaults[0].accounts).toEqual(["expenses:food", "assets:checking"]);
        expect(withDefaults[1].accounts).toContain("equity:unrealized gains");
        expect(entryAccounts(withDefaults)).toEqual(["assets:checking", "assets:fund", "equity:unrealized gains", "expenses:food"]);
    });
});

describe("UNIT entries — the Unusual chip", () => {
    const verdict = (groups: string[]): UnusualAmount => ({
        account: "expenses:rent",
        commodity: "$",
        kind: "high",
        projected: dec(4200000, 2),
        usual: dec(420000, 2),
        months: 12,
        groups,
    });

    it("hands each rule the verdicts that name it, and only those", () => {
        const entries = entriesOf(file(), DECLARED, null, [verdict(["rule:0"])]);
        const flagged = entries.filter((entry) => entryMatches(entry, "unusual")).map((entry) => entry.key);
        expect(flagged).toEqual(["rule:0"]);
        expect(filterCounts(entries).unusual).toBe(1);
        expect(entries.find((entry) => entry.key === "rule:0")?.unusual).toHaveLength(1);
    });

    it("ignores a verdict for a rule no longer in the scenario", () => {
        const entries = entriesOf(file(), DECLARED, null, [verdict(["rule:99"])]);
        expect(filterCounts(entries).unusual).toBe(0);
    });
});

describe("UNIT entries — line rates", () => {
    it("hands each rule its own lines' rates, by line id", () => {
        const rates = [
            {group: "rule:0", line: "a", firesPerYear: 26, perMonth: dec(100, 2)},
            {group: "rule:1", line: "b", firesPerYear: 1, perMonth: dec(200, 2)},
        ];
        const rule = entriesOf(file(), DECLARED, null, [], rates).find((entry) => entry.key === "rule:0");
        expect(rule?.kind === "rule" ? [...rule.rates.keys()] : null).toEqual(["a"]);
    });
});

describe("UNIT entries — moving (any entry, anywhere the file can store it)", () => {
    it("moves an entry to an index, past file text and across kinds", () => {
        expect(keys(moveEntry(file(), "auto:0", 0))).toEqual(["auto:0", "fixed:0", "comment:0", "rule:0", "off:0", "rule:1", "rule:2", "comment:1", "rule:3"]);
        expect(keys(moveEntry(file(), "comment:0", 8)).at(-1)).toBe("comment:0");
    });

    it("never moves file text, and a no-op move is the same scenario", () => {
        const scenario = file();
        expect(moveEntry(scenario, "fixed:0", 3)).toBe(scenario);
        expect(moveEntry(scenario, "rule:0", 2)).toBe(scenario);
        expect(moveEntryBy(scenario, "fixed:0", 1)).toBe(scenario);
    });

    it("moves one place up and down, and the ends go nowhere", () => {
        expect(keys(moveEntryBy(file(), "rule:2", -1)).slice(4, 6)).toEqual(["rule:2", "rule:1"]);
        const last = file();
        expect(moveEntryBy(last, "auto:0", 1)).toBe(last);
    });

    it("steps move independently: hledger does not care about their order", () => {
        const moved = moveEntry(file(), "rule:2", 1);
        expect(keys(moved).indexOf("rule:2")).toBeLessThan(keys(moved).indexOf("rule:1"));
        expect(entriesOf(moved, DECLARED).find((entry) => entry.key === "rule:2")).toMatchObject({step: {index: 2, of: 2}});
    });
});

describe("UNIT entries — delete, turn off, insert", () => {
    it("deletes an entry and everything it holds; file text never", () => {
        const scenario = file();
        expect(removeEntry(scenario, "rule:0").lines.some((l) => l.group === "rule:0")).toBe(false);
        expect(keys(removeEntry(scenario, "comment:1"))).not.toContain("comment:1");
        expect(removeEntry(scenario, "comment:1").comments.map((c) => c.key)).toEqual(["comment:0"]);
        expect(removeEntry(scenario, "fixed:0")).toBe(scenario);
    });

    it("turns a rule, a one-off and an `=` rule off and back on; never a comment", () => {
        const off = toggleDisabled(file(), "rule:3");
        expect(off.layout.find((candidate) => candidate.key === "rule:3")?.disabled).toBe(true);
        expect(toggleDisabled(off, "rule:3").layout.find((candidate) => candidate.key === "rule:3")?.disabled).toBe(false);
        const scenario = file();
        expect(toggleDisabled(scenario, "comment:0")).toBe(scenario);
        expect(setDisabled(scenario, "off:0", true)).toBe(scenario);
    });

    it("turning off changes the run body and nothing else", () => {
        const before = scenarioToWire(file());
        const after = scenarioToWire(toggleDisabled(file(), "rule:0"));
        expect(after.lines).toEqual(before.lines);
        expect(after.layout?.find((candidate) => candidate.key === "rule:0")?.disabled).toBe(true);
    });

    it("inserts directly after a key, or at the end", () => {
        const payload = {kind: "comment" as const, comment: {key: "comment-9", style: "note" as const, raw: "", text: "x", edited: true}};
        expect(keys(insertEntry(file(), payload, "rule:0")).slice(2, 4)).toEqual(["rule:0", "comment-9"]);
        expect(keys(insertEntry(file(), payload, null)).at(-1)).toBe("comment-9");
    });

    it("an attached comment edited back to the file's own text is the file's again", () => {
        const edited = setAttached(file(), "rule:0", "Paid weekly.");
        expect(edited.layout[2].attachedText).toBe("Paid weekly.");
        expect("attachedText" in setAttached(edited, "rule:0", "Paid monthly.").layout[2]).toBe(false);
    });

    it("an edited comment is marked edited, so a save sends its text", () => {
        const edited = setComment(file(), "comment:1", "Assumes 2% rises.", "note");
        expect(edited.comments[1]).toMatchObject({text: "Assumes 2% rises.", edited: true});
        expect(scenarioToWire(edited).comments?.[1]).toEqual({key: "comment:1", style: "note", text: "Assumes 2% rises.", previous: "; Assumes no rises.\n"});
    });
});

describe("UNIT entries — duplicate, and duplicate as alternative", () => {
    it("a copy takes fresh keys and fresh posting ids, so it is never a step of the original", () => {
        const copy = copyEntry(file(), "rule:1");
        expect(copy?.payload.kind).toBe("rule");
        if (copy?.payload.kind !== "rule") return;
        expect(copy.payload.lines[0].group).not.toBe("rule:1");
        expect(copy.payload.lines[0].id).not.toBe("payroll");
        expect(copy.item).toMatchObject({origin: null, disabled: false, raw: ""});
    });

    it("a copy of an estimated rule is AUTHORED, and carries the attached comment", () => {
        const scenario = file();
        scenario.lines[0] = {...scenario.lines[0], source: "unbudgeted"};
        const copy = copyEntry(scenario, "rule:0");
        expect(copy?.payload.kind === "rule" && copy.payload.lines.every((l) => l.source === "journal")).toBe(true);
        expect(copy?.item.attached).toBe("; Paid monthly.\n");
    });

    it("duplicate inserts the copy directly below", () => {
        const done = duplicateEntry(file(), "rule:3");
        expect(done).not.toBeNull();
        if (done === null) return;
        const at = keys(done.scenario).indexOf("rule:3");
        expect(keys(done.scenario)[at + 1]).toBe(done.key);
        expect(done.scenario.events).toHaveLength(2);
    });

    it("duplicate as alternative also turns the original off, in the same scenario", () => {
        const done = duplicateAsAlternative(file(), "auto:0");
        expect(done?.scenario.layout.find((candidate) => candidate.key === "auto:0")?.disabled).toBe(true);
        expect(done?.scenario.layout.find((candidate) => candidate.key === done.key)?.disabled).toBe(false);
        expect(done?.scenario.autoRules.find((rule) => rule.key === done.key)?.block).toBeNull();
    });

    it("a copy keeps every amount's cost and lot", () => {
        const scenario = file();
        scenario.lines[0] = {...scenario.lines[0], amount: {...scenario.lines[0].amount, annotation: "@@ $23.50"}};
        scenario.events[0] = {
            ...scenario.events[0],
            postings: [
                {...scenario.events[0].postings[0], amount: {commodity: "VTI", quantity: dec(3, 0), precision: 0, annotation: "{$250.00} [2026-01-15]"}},
            ],
        };
        const rule = copyEntry(scenario, "rule:0");
        expect(rule?.payload.kind === "rule" && rule.payload.lines.map((l) => l.amount.annotation)).toEqual(["@@ $23.50", undefined]);
        const event = duplicateEntry(scenario, "rule:3");
        expect(event?.scenario.events.map((e) => e.postings[0].amount.annotation)).toEqual(["{$250.00} [2026-01-15]", "{$250.00} [2026-01-15]"]);
        // And on the wire, where the run and the preview read it.
        const wire = event === null || event === undefined ? null : scenarioToWire(event.scenario);
        expect(wire?.events.map((e) => e.postings[0].amount.annotation)).toEqual(["{$250.00} [2026-01-15]", "{$250.00} [2026-01-15]"]);
    });

    it("comments duplicate too; file text does not", () => {
        expect(duplicateEntry(file(), "comment:1")?.scenario.comments).toHaveLength(3);
        expect(duplicateEntry(file(), "fixed:0")).toBeNull();
    });
});

describe("UNIT entries — add", () => {
    const context = {commodity: "$", date: "2027-06-01", assetPrefix: "assets:", cash: "assets:checking"};

    it("adds each kind blank, after the given entry", () => {
        const flow = addEntry(file(), "flow", "rule:0", context);
        expect(keys(flow.scenario)[3]).toBe(flow.key);
        const asset = addEntry(file(), "asset", null, context);
        expect(asset.scenario.lines.at(-1)).toMatchObject({role: "asset", account: "assets:"});
        const oneoff = addEntry(file(), "oneoff", null, context);
        expect(oneoff.scenario.events.at(-1)?.date).toBe("2027-06-01");
        const auto = addEntry(file(), "auto", null, context);
        expect(auto.scenario.autoRules.at(-1)?.form?.counter).toBe("assets:checking");
        const section = addEntry(file(), "section", null, context);
        expect(section.scenario.comments.at(-1)).toMatchObject({style: "section", raw: "", edited: true});
    });
});

describe("UNIT entries — step changes", () => {
    it("splits the WHOLE block at a date: every posting bounded, a new block from it", () => {
        const split = splitBlock(file(), "rule:0", "2027-06-01");
        expect(split?.before.map((l) => l.period.raw)).toEqual(["monthly to 2027-06-01", "monthly to 2027-06-01"]);
        expect(split?.after.map((l) => [l.id, l.period.raw])).toEqual([
            ["rule:0:0", "monthly from 2027-06-01"],
            ["rule:0:1", "monthly from 2027-06-01"],
        ]);
        expect(new Set(split?.after.map((l) => l.group)).size).toBe(1);
        expect(split?.after[0].group).not.toBe("rule:0");
    });

    it("both halves of a split keep each posting's cost and lot", () => {
        const scenario = file();
        scenario.lines[1] = {...scenario.lines[1], amount: {...scenario.lines[1].amount, annotation: "@ $1.15"}};
        const split = splitBlock(scenario, "rule:0", "2027-06-01");
        expect(split?.before.map((l) => l.amount.annotation)).toEqual([undefined, "@ $1.15"]);
        expect(split?.after.map((l) => l.amount.annotation)).toEqual([undefined, "@ $1.15"]);
    });

    it("adds the step directly below, and the pair reads as a step", () => {
        const done = addStep(file(), "rule:0", "2027-06-01");
        expect(done).not.toBeNull();
        if (done === null) return;
        expect(keys(done.scenario)[3]).toBe(done.key);
        expect(entriesOf(done.scenario, DECLARED).find((entry) => entry.key === done.key)).toMatchObject({step: {index: 2, of: 2}});
    });

    it("refuses an asset rule, a date outside the span, and a period it cannot rebuild", () => {
        expect(stepProblem([line({role: "asset"})], "2027-01-01")).toMatch(/asset/);
        expect(
            stepProblem([line({period: {raw: "monthly to 2027-01-01", simple: "monthly", base: null, from: null, to: "2027-01-01"}})], "2027-06-01")
        ).toMatch(/inside/);
        expect(stepProblem([line({period: {raw: "every weekday", simple: null, base: null, from: null, to: null}})], "2027-06-01")).toMatch(/split/);
        expect(addStep(file(), "rule:3", "2027-06-01")).toBeNull();
    });

    it("merging gives back one rule spanning both, in the earlier segment's place", () => {
        const merged = mergeSteps(file(), "rule:2");
        expect(merged?.key).toBe("rule:1");
        expect(keys(merged?.scenario ?? file())).not.toContain("rule:2");
        expect(merged?.scenario.lines.find((l) => l.group === "rule:1")?.period.raw).toBe("monthly");
        expect(mergeSteps(file(), "rule:0")).toBeNull();
    });
});
