import {describe, expect, it} from "vitest";
import {
    declarationsOf,
    combinedSave,
    declarations,
    defaultTargetFile,
    deleteSaveRequest,
    directiveDiff,
    directiveText,
    effectiveType,
    getTag,
    inferTracker,
    inheritedClearing,
    inheritedRows,
    inheritedTag,
    inView,
    isClosed,
    isDirty,
    isIsoDate,
    matchesQuery,
    mergedRows,
    noteWouldMisparse,
    ordered,
    parseDirective,
    planBulk,
    setTag,
    SPECIAL_TAGS,
    targetFileFor,
    toEdit,
    toForm,
    toggled,
    toSaveRequest,
    trackerKind,
    unknownValue,
    validateForm,
    validateName,
    WRITE_ORDER,
    type RowFacts,
} from "./model";
import type {AccountEntry, AccountFile, AccountInfo} from "./types";

function entry(over: Partial<AccountEntry> = {}): AccountEntry {
    return {journalId: "main.journal", index: 0, line: 2, name: "assets:cash", tags: [], note: "", ...over};
}

function file(over: Partial<AccountFile> = {}): AccountFile {
    return {journalId: "main.journal", label: "main.journal", revision: "rev1", writable: true, accounts: [], ...over};
}

function info(over: Partial<AccountInfo> = {}): AccountInfo {
    return {
        name: "x",
        type: null,
        typeSource: "none",
        typeFrom: null,
        postings: 0,
        first: null,
        last: null,
        figure: null,
        spark: null,
        sparkKind: "bar",
        virtualOnly: false,
        allOnes: false,
        assertions: false,
        timeSource: false,
        commodities: [],
        invoiceTagged: false,
        billTagged: false,
        netZero: false,
        closed: null,
        recentTags: [],
        goal: null,
        nameHint: null,
        ...over,
    };
}

describe("declarations", () => {
    const decl = (journalId: string, index: number, name: string, repeat?: boolean) => ({
        journalId,
        index,
        line: index + 1,
        name,
        tags: [],
        note: "",
        ...(repeat === undefined ? {} : {repeat}),
    });
    const file = (journalId: string, accounts: ReturnType<typeof decl>[]) => ({journalId, label: journalId, revision: "r", writable: true, accounts});

    it("keeps the first declaration of an account declared twice, as the engine marks it", () => {
        // main.journal is listed first but its declaration is the later one.
        const files = [
            file("main.journal", [decl("main.journal", 0, "assets:x", true)]),
            file("accounts.journal", [decl("accounts.journal", 0, "assets:x", false)]),
        ];
        expect(declarations(files).get("assets:x")?.journalId).toBe("accounts.journal");
        expect(declarationsOf("assets:x", files).map((e) => e.journalId)).toEqual(["accounts.journal", "main.journal"]);
    });

    it("keeps the first in listing order without the engine's mark", () => {
        const files = [file("a.journal", [decl("a.journal", 0, "assets:x"), decl("a.journal", 1, "assets:x")])];
        expect(declarations(files).get("assets:x")?.index).toBe(0);
    });
});

describe("mergedRows", () => {
    it("merges declared accounts with every known name, sorted", () => {
        const declared = entry({name: "assets:cash"});
        const rows = mergedRows(["expenses:food", "assets:cash"], [file({accounts: [declared]})]);
        expect(rows.map((r) => r.name)).toEqual(["assets:cash", "expenses:food"]);
        expect(rows[0]?.entry).toBe(declared);
        expect(rows[1]?.entry).toBeNull();
    });

    it("folds in a declared account no posting mentions, and every account the engine knows", () => {
        const declared = entry({name: "liabilities:credit-card"});
        const rows = mergedRows([], [file({accounts: [declared]})], [info({name: "expenses:travel"})]);
        expect(rows.map((r) => r.name)).toEqual(["expenses:travel", "liabilities:credit-card"]);
        expect(rows[0]?.info?.name).toBe("expenses:travel");
        expect(rows[1]?.entry).toBe(declared);
    });

    it("merges across multiple files", () => {
        const a = entry({name: "assets:cash", journalId: "accounts.journal"});
        const b = entry({name: "expenses:food", journalId: "main.journal"});
        const rows = mergedRows([], [file({journalId: "accounts.journal", accounts: [a]}), file({journalId: "main.journal", accounts: [b]})]);
        expect(rows.map((r) => r.name)).toEqual(["assets:cash", "expenses:food"]);
    });
});

describe("SPECIAL_TAGS", () => {
    it("every closed tag lists at least one option, each with a value and a label", () => {
        for (const spec of SPECIAL_TAGS) {
            if (spec.kind !== "closed") continue;
            expect(spec.options?.length).toBeGreaterThan(0);
            for (const option of spec.options ?? []) {
                expect(option.value).not.toBe("");
                expect(option.label).not.toBe("");
            }
        }
    });

    it("writes clearing after kpi and before closed, and the Track tags last", () => {
        expect(WRITE_ORDER.slice(WRITE_ORDER.indexOf("kpi"), WRITE_ORDER.indexOf("kpi") + 4)).toEqual(["kpi", "clearing", "closed", "track"]);
        expect(WRITE_ORDER.at(-1)).toBe("tags");
    });
});

describe("the form", () => {
    it("starts from the declaration's tags and note, or empty", () => {
        const form = toForm("assets:cash", entry({tags: [{name: "type", value: "C"}], note: "wallet"}));
        expect(getTag(form, "type")).toBe("C");
        expect(form.note).toBe("wallet");
        expect(toForm("new:one", null)).toEqual({name: "new:one", tags: [], note: ""});
    });

    it("reads a known tag case-insensitively, but clearing only exactly", () => {
        const form = toForm(
            "a",
            entry({
                tags: [
                    {name: "Type", value: "A"},
                    {name: "Clearing", value: ""},
                ],
            })
        );
        expect(getTag(form, "type")).toBe("A");
        expect(getTag(form, "clearing")).toBeNull();
    });

    it("sets a tag in place, appends a new one, and removes on null or an empty closed value", () => {
        let form = toForm(
            "a",
            entry({
                tags: [
                    {name: "type", value: "A"},
                    {name: "yahoo", value: "VTI"},
                ],
            })
        );
        form = setTag(form, "type", "C");
        expect(form.tags[0]).toEqual({name: "type", value: "C"});
        form = setTag(form, "bsterm", "current");
        expect(form.tags.at(-1)).toEqual({name: "bsterm", value: "current"});
        form = setTag(form, "bsterm", "");
        expect(getTag(form, "bsterm")).toBeNull();
        form = setTag(form, "clearing", "");
        expect(getTag(form, "clearing")).toBe("");
        form = setTag(form, "clearing", null);
        expect(getTag(form, "clearing")).toBeNull();
    });

    it("orders a save's tags: known ones by WRITE_ORDER (lowercased), the rest in file order, blank rows dropped", () => {
        const tags = ordered([
            {name: "yahoo", value: "VTI"},
            {name: "clearing", value: ""},
            {name: "Holdings", value: "stock"},
            {name: "", value: "x"},
            {name: "type", value: "A"},
            {name: "mine", value: "1"},
        ]);
        expect(tags.map((t) => t.name)).toEqual(["type", "holdings", "clearing", "yahoo", "mine"]);
    });

    it("is dirty only when a save would write something", () => {
        const base = entry({
            tags: [
                {name: "yahoo", value: "VTI"},
                {name: "type", value: "A"},
            ],
            note: "n",
        });
        expect(isDirty(base, toForm(base.name, base))).toBe(false);
        expect(isDirty(base, setTag(toForm(base.name, base), "type", "C"))).toBe(true);
        expect(isDirty(base, {...toForm(base.name, base), note: "other"})).toBe(true);
        expect(isDirty(null, toForm("new", null))).toBe(false);
    });

    it("keeps a closed tag's unknown value, and says so", () => {
        const base = entry({tags: [{name: "holdings", value: "shares"}]});
        const form = setTag(toForm(base.name, base), "type", "A");
        expect(toEdit(base, form)).toEqual({
            kind: "replace",
            index: 0,
            tags: [
                {name: "type", value: "A"},
                {name: "holdings", value: "shares"},
            ],
            note: "",
        });
        expect(unknownValue({name: "holdings", value: "shares"})).toContain("Kept as written");
        expect(unknownValue({name: "holdings", value: "Stock"})).toBeNull();
        expect(unknownValue({name: "yahoo", value: "x"})).toBeNull();
    });
});

describe("inheritance", () => {
    const files = [
        file({
            accounts: [
                entry({
                    name: "assets:receivable",
                    tags: [
                        {name: "type", value: "A"},
                        {name: "bsterm", value: "current"},
                        {name: "name", value: "AR"},
                    ],
                }),
                entry({name: "transfers", index: 1, tags: [{name: "clearing", value: ""}]}),
            ],
        }),
    ];
    const declared = declarations(files);

    it("takes the nearest declared ancestor's value, but never name:", () => {
        expect(inheritedTag("assets:receivable:alder-co", "bsterm", declared)).toEqual({value: "current", from: "assets:receivable"});
        expect(inheritedTag("assets:receivable:alder-co", "name", declared)).toBeNull();
        expect(inheritedClearing("transfers:cc", files)).toBe("transfers");
        expect(inheritedClearing("assets:cash", files)).toBeNull();
    });

    it("lists the inherited tags the account doesn't set itself", () => {
        const rows = inheritedRows("assets:receivable:alder-co", [{name: "bsterm", value: "noncurrent"}], declared);
        expect(rows).toEqual([{name: "type", value: "A", from: "assets:receivable"}]);
    });

    it("gives the effective type: own, then the engine's, then a declared parent's", () => {
        const child = toForm("assets:receivable:alder-co", null);
        expect(effectiveType(child, null, declared)).toEqual({code: "A", source: "inherited", from: "assets:receivable"});
        expect(effectiveType(setTag(child, "type", "C"), null, declared).source).toBe("own");
        expect(effectiveType(toForm("expenses:x", null), info({type: "X", typeSource: "name"}), declared)).toEqual({code: "X", source: "name", from: null});
        expect(effectiveType(toForm("gastos:x", null), null, declared).code).toBeNull();
    });
});

describe("trackers", () => {
    it("infers check, sum, level and duration from the evidence, and nothing for money", () => {
        expect(inferTracker(info({postings: 64, virtualOnly: true, allOnes: true}))?.kind).toBe("check");
        expect(inferTracker(info({postings: 3, virtualOnly: true}))?.kind).toBe("sum");
        expect(inferTracker(info({postings: 3, virtualOnly: true, assertions: true}))?.kind).toBe("level");
        expect(inferTracker(info({postings: 3, timeSource: true}))?.kind).toBe("duration");
        expect(inferTracker(info({postings: 3}))).toBeNull();
        expect(inferTracker(null)).toBeNull();
    });

    it("prefers the account's own track:, then a parent's, then the guess", () => {
        const declared = declarations([file({accounts: [entry({name: "fitness", tags: [{name: "track", value: "sum"}]})]})]);
        const run = toForm("fitness:run", null);
        expect(trackerKind(run, null, declared)).toEqual({kind: "sum", source: "inherited", evidence: "fitness"});
        expect(trackerKind(setTag(run, "track", "level"), null, declared)?.source).toBe("own");
        expect(trackerKind(toForm("habits:meditate", null), info({postings: 2, virtualOnly: true, allOnes: true}), new Map())?.source).toBe("inferred");
    });
});

describe("validation", () => {
    it("checks names as ledgeline_core::accounts::check_name does", () => {
        expect(validateName("")).not.toBeNull();
        expect(validateName(" lead")).not.toBeNull();
        expect(validateName("a;b")).not.toBeNull();
        expect(validateName("a#b")).not.toBeNull();
        expect(validateName("a  b")).not.toBeNull();
        expect(validateName("a\u0001")).not.toBeNull();
        expect(validateName("assets:bank checking")).toBeNull();
    });

    it("refuses commas in values, bad tag names, a doubled known tag, a non-date closed:, and a note that reads as a tag", () => {
        const messages = (tags: {name: string; value: string}[], note = "") => validateForm({name: "a", tags, note}).map((p) => p.message);
        expect(messages([{name: "bsgroup", value: "a, b"}])[0]).toContain('"Balance sheet line" may not contain ","');
        expect(messages([{name: "my tag", value: "x"}])[0]).toContain("whitespace");
        expect(messages([{name: "a:b", value: "x"}])[0]).toContain('"," or ":"');
        expect(messages([{name: "mine", value: "a,b"}])[0]).toContain("may not contain");
        expect(
            messages([
                {name: "type", value: "A"},
                {name: "Type", value: "L"},
            ])[0]
        ).toContain("set twice");
        expect(messages([{name: "closed", value: "2026-02-30"}])[0]).toContain("YYYY-MM-DD");
        expect(messages([{name: "closed", value: "2026-02-28"}])).toEqual([]);
        expect(messages([], "see: invoice 12")[0]).toContain("read back as a tag");
        expect(messages([{name: "", value: "ignored"}])).toEqual([]);
    });

    it("finds the segment of a note that would misparse", () => {
        expect(noteWouldMisparse("opened 2019")).toBeNull();
        expect(noteWouldMisparse("ok, see: this")).toBe("see: this");
        expect(noteWouldMisparse(":leading colon")).toBeNull();
    });

    it("reads dates with integer math", () => {
        expect(isIsoDate("2024-02-29")).toBe(true);
        expect(isIsoDate("2023-02-29")).toBe(false);
        expect(isIsoDate("2026-13-01")).toBe(false);
        expect(isIsoDate("26-01-01")).toBe(false);
    });
});

describe("saves", () => {
    it("replaces a declared line and declares a new one", () => {
        const base = entry({index: 3});
        expect(toSaveRequest("r", base, setTag(toForm(base.name, base), "type", "C"))).toEqual({
            revision: "r",
            edits: [{kind: "replace", index: 3, tags: [{name: "type", value: "C"}], note: ""}],
        });
        expect(toEdit(null, setTag(toForm("new:one", null), "type", "X"))).toEqual({
            kind: "declare",
            name: "new:one",
            tags: [{name: "type", value: "X"}],
            note: "",
        });
        expect(deleteSaveRequest("r", 4)).toEqual({revision: "r", edits: [{kind: "delete", index: 4}]});
    });

    it("defaults new declarations to the last file, or the file declaring a parent", () => {
        const a = file({journalId: "accounts.journal", accounts: [entry({name: "assets:receivable", journalId: "accounts.journal"})]});
        const b = file({journalId: "main.journal"});
        expect(defaultTargetFile([a, b])?.journalId).toBe("main.journal");
        expect(defaultTargetFile([])).toBeNull();
        expect(targetFileFor("assets:receivable:new", [a, b], declarations([a, b]))?.journalId).toBe("accounts.journal");
        expect(targetFileFor("expenses:new", [a, b], declarations([a, b]))?.journalId).toBe("main.journal");
    });

    it("combines this account's save with a suggestion's edit to its parent, grouped by file", () => {
        const parent = entry({name: "assets:receivable", journalId: "accounts.journal", index: 2, tags: [{name: "type", value: "A"}]});
        const files = [file({journalId: "accounts.journal", revision: "r-acc", accounts: [parent]}), file({journalId: "main.journal", revision: "r-main"})];
        const declared = declarations(files);
        const extra = new Map([["assets:receivable", setTag(toForm(parent.name, parent), "kpi", "receivable")]]);
        const result = combinedSave(toForm("assets:receivable:alder-co", null), null, files[0] as AccountFile, extra, files, declared);
        expect(result).toEqual({
            ok: true,
            body: {
                files: [
                    {
                        journalId: "accounts.journal",
                        revision: "r-acc",
                        edits: [
                            {kind: "declare", name: "assets:receivable:alder-co", tags: [], note: ""},
                            {
                                kind: "replace",
                                index: 2,
                                tags: [
                                    {name: "type", value: "A"},
                                    {name: "kpi", value: "receivable"},
                                ],
                                note: "",
                            },
                        ],
                    },
                ],
            },
        });
    });
});

describe("the directive", () => {
    it("writes known tags first, then the rest, then the note", () => {
        expect(
            directiveText(
                "assets:vti",
                [
                    {name: "yahoo", value: "VTI"},
                    {name: "type", value: "A"},
                    {name: "clearing", value: ""},
                ],
                "bought through work"
            )
        ).toBe("account assets:vti  ; type: A, clearing:, yahoo: VTI, bought through work");
        expect(directiveText("a", [], "")).toBe("account a");
    });

    it("marks added, removed and changed tags", () => {
        const pieces = directiveDiff(
            [
                {name: "type", value: "A"},
                {name: "qif", value: "Invst"},
            ],
            [
                {name: "type", value: "C"},
                {name: "bsterm", value: "current"},
            ],
            "n"
        );
        expect(pieces).toEqual([
            {kind: "del", text: "type: A"},
            {kind: "ins", text: "type: C"},
            {kind: "ins", text: "bsterm: current"},
            {kind: "del", text: "qif: Invst"},
            {kind: "note", text: "n"},
        ]);
    });

    it("reads an edited line back into tags and a note, and refuses a different name", () => {
        expect(parseDirective("account assets:vti  ; type: A, holdings: stock, bought through work", "assets:vti")).toEqual({
            ok: true,
            tags: [
                {name: "type", value: "A"},
                {name: "holdings", value: "stock"},
            ],
            note: "bought through work",
        });
        expect(parseDirective("account assets:vti", "assets:vti")).toEqual({ok: true, tags: [], note: ""});
        const renamed = parseDirective("account assets:other  ; type: A", "assets:vti");
        expect(renamed.ok).toBe(false);
        expect(parseDirective("acct x", "x").ok).toBe(false);
    });
});

describe("bulk", () => {
    const files = [
        file({
            journalId: "accounts.journal",
            revision: "r1",
            accounts: [
                entry({name: "expenses:hosting", journalId: "accounts.journal", index: 0, tags: [{name: "issection", value: "opex"}]}),
                entry({name: "expenses:software", journalId: "accounts.journal", index: 1}),
            ],
        }),
        file({journalId: "main.journal", revision: "r2"}),
    ];

    it("plans one request across files: replaces declared lines, declares the rest, skips what already says it", () => {
        const plan = planBulk(["expenses:hosting", "expenses:software", "expenses:travel"], {key: "issection", value: "opex"}, files, () => files[1] ?? null);
        expect(plan.changed).toBe(2);
        expect(plan.added).toBe(1);
        expect(plan.lines.find((l) => l.name === "expenses:hosting")?.same).toBe(true);
        expect(plan.problem).toBeNull();
        expect(plan.body.files).toEqual([
            {journalId: "accounts.journal", revision: "r1", edits: [{kind: "replace", index: 1, tags: [{name: "issection", value: "opex"}], note: ""}]},
            {
                journalId: "main.journal",
                revision: "r2",
                edits: [{kind: "declare", name: "expenses:travel", tags: [{name: "issection", value: "opex"}], note: ""}],
            },
        ]);
    });

    it("removes a tag, leaving undeclared accounts alone", () => {
        const plan = planBulk(["expenses:hosting", "expenses:travel"], {key: "issection", value: null}, files, () => files[1] ?? null);
        expect(plan.changed).toBe(1);
        expect(plan.body.files).toEqual([{journalId: "accounts.journal", revision: "r1", edits: [{kind: "replace", index: 0, tags: [], note: ""}]}]);
    });

    it("reports a value no account may hold", () => {
        const plan = planBulk(["expenses:software"], {key: "closed", value: "soon"}, files, () => null);
        expect(plan.problem).toContain("YYYY-MM-DD");
    });

    it("toggles a selection without mutating it", () => {
        const before = new Set(["a"]);
        expect([...toggled(before, "b")]).toEqual(["a", "b"]);
        expect([...toggled(before, "a")]).toEqual([]);
        expect([...before]).toEqual(["a"]);
    });
});

describe("filtering", () => {
    const facts = (over: Partial<RowFacts> = {}): RowFacts => ({type: null, tracker: null, attention: 0, closed: null, ...over});
    const row = (name: string, tags: {name: string; value: string}[] | null = null) => ({name, entry: tags === null ? null : entry({name, tags}), info: null});

    it("matches words against the name, and type:, track:, undeclared, closed and tag tokens against the facts", () => {
        expect(matchesQuery(row("assets:bank:checking"), facts(), "bank")).toBe(true);
        expect(matchesQuery(row("assets:bank:checking"), facts(), "savings")).toBe(false);
        expect(matchesQuery(row("assets:bank:checking"), facts({type: "C"}), "type:a")).toBe(true);
        expect(matchesQuery(row("assets:bank:checking"), facts({type: "C"}), "type:c")).toBe(true);
        expect(matchesQuery(row("assets:bank:checking"), facts({type: "C"}), "type:x")).toBe(false);
        expect(matchesQuery(row("fitness:run"), facts({tracker: "sum"}), "track:")).toBe(true);
        expect(matchesQuery(row("fitness:run"), facts({tracker: "sum"}), "track:check")).toBe(false);
        expect(matchesQuery(row("expenses:x"), facts(), "undeclared")).toBe(true);
        expect(matchesQuery(row("expenses:x", []), facts(), "undeclared")).toBe(false);
        expect(matchesQuery(row("expenses:x", [{name: "issection", value: "opex"}]), facts(), "issection:opex")).toBe(true);
        expect(matchesQuery(row("expenses:x", []), facts({closed: "2025-01-01"}), "closed")).toBe(true);
        expect(matchesQuery(row("assets:bank:checking"), facts(), "bank:check")).toBe(true);
    });

    it("puts rows in views, and reads closed dates against today", () => {
        expect(inView(facts({type: "A"}), "money")).toBe(true);
        expect(inView(facts(), "money")).toBe(false);
        expect(inView(facts({tracker: "sum"}), "trackers")).toBe(true);
        expect(inView(facts({attention: 1}), "attention")).toBe(true);
        expect(isClosed("2026-01-31", "2026-02-01")).toBe(true);
        expect(isClosed("2026-01-31", "2026-01-31")).toBe(false);
        expect(isClosed(null, "2026-01-31")).toBe(false);
    });
});
