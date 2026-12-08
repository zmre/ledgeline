// The suggestion rules (design README, "Suggestion rules") over an invented
// book shaped like the mockups' `data.js`. No real journal.
import {describe, expect, it} from "vitest";
import {declarations, mergedRows, setTag, toForm, type AccountRow} from "./model";
import {allSuggestions, attentionCount, childrenIndex, dismissKey, MAX_SUGGESTIONS, suggestionsFor, type SuggestionInput} from "./suggestions";
import type {AccountEntry, AccountFile, AccountInfo} from "./types";

let line = 0;
function decl(name: string, tags: Record<string, string> = {}): AccountEntry {
    line += 1;
    return {journalId: "accounts.journal", index: line, line, name, tags: Object.entries(tags).map(([n, value]) => ({name: n, value})), note: ""};
}

function info(name: string, over: Partial<AccountInfo> = {}): AccountInfo {
    return {
        name,
        type: null,
        typeSource: "none",
        typeFrom: null,
        postings: 10,
        first: null,
        last: null,
        figure: null,
        spark: null,
        sparkKind: "bar",
        virtualOnly: false,
        allOnes: false,
        assertions: false,
        timeSource: false,
        commodities: ["$"],
        invoiceTagged: false,
        billTagged: false,
        netZero: false,
        closed: null,
        recentTags: [],
        goal: null,
        ...over,
    };
}

const FILES: AccountFile[] = [
    {
        journalId: "accounts.journal",
        label: "accounts.journal",
        revision: "r",
        writable: true,
        accounts: [
            decl("assets:bank:checking", {type: "A"}),
            decl("assets:receivable", {type: "A", bsterm: "current"}),
            decl("assets:receivable:alder-co"),
            decl("assets:receivable:birchwood"),
            decl("expenses:hosting", {type: "X", issection: "opex"}),
            decl("expenses:software"),
            decl("liabilities:mortgage", {type: "L"}),
            decl("liabilities:deferred-revenue", {type: "L"}),
            decl("equity:transfers", {type: "E"}),
            decl("fitness:run", {track: "sum", tags: "type route"}),
        ],
    },
];

const INFOS: AccountInfo[] = [
    info("expenses:software", {type: "X", typeSource: "name"}),
    info("expenses:hosting", {type: "X", typeSource: "own"}),
    info("assets:receivable:alder-co", {type: "A", typeSource: "inherited", typeFrom: "assets:receivable"}),
    info("assets:receivable:birchwood", {type: "A", typeSource: "inherited", typeFrom: "assets:receivable"}),
    info("gastos:food", {type: null}),
    info("equity:transfers", {type: "E", typeSource: "own", netZero: true}),
    info("habits:meditate", {postings: 64, virtualOnly: true, allOnes: true}),
    info("fitness:run", {
        virtualOnly: true,
        commodities: ["mi"],
        recentTags: [
            {name: "shoes", count: 31},
            {name: "type", count: 50},
        ],
    }),
];

const ROWS = mergedRows([], FILES, INFOS);
const DECLARED = declarations(FILES);
const CHILDREN = childrenIndex(ROWS);

function input(name: string, over: Partial<SuggestionInput> = {}): SuggestionInput {
    const row = ROWS.find((r) => r.name === name) as AccountRow;
    return {row, form: toForm(name, row.entry), childrenOf: CHILDREN, declared: DECLARED, app: "reporter", bankLinked: false, dismissed: [], ...over};
}

const rules = (name: string, over: Partial<SuggestionInput> = {}) => allSuggestions(input(name, over)).map((s) => `${s.rule} ${s.tag}:${s.value}`);

describe("money rules", () => {
    it("S1 declares a type guessed from the name, and S8 matches a declared sibling", () => {
        expect(rules("expenses:software")).toEqual(["S1 type:X", "S8 issection:opex"]);
        const s8 = allSuggestions(input("expenses:software")).find((s) => s.rule === "S8");
        expect(s8?.reason).toContain("expenses:hosting, your other declared expense, uses issection: opex");
    });

    it("stops suggesting what the form already sets", () => {
        const row = input("expenses:software");
        expect(allSuggestions({...row, form: setTag(setTag(row.form, "type", "X"), "issection", "cogs")})).toEqual([]);
    });

    it("S2 asks for a type when there is none at all", () => {
        expect(rules("gastos:food")).toEqual(["S2 type:"]);
    });

    it("S3 turns a bank-named or bank-linked asset into Cash", () => {
        expect(rules("assets:bank:checking")).toContain("S3 type:C");
    });

    it("S4 writes kpi: receivable to the parent named receivable, covering its siblings", () => {
        const s4 = allSuggestions(input("assets:receivable:alder-co")).find((s) => s.rule === "S4");
        expect(s4?.target).toBe("assets:receivable");
        expect(s4?.value).toBe("receivable");
        expect(s4?.reason).toContain("covers all 2 customer accounts");
    });

    it("S4 is satisfied by an inherited kpi:", () => {
        const files: AccountFile[] = [
            {...(FILES[0] as AccountFile), accounts: [decl("assets:receivable", {type: "A", kpi: "receivable"}), decl("assets:receivable:x")]},
        ];
        const rows = mergedRows([], files, []);
        const row = rows.find((r) => r.name === "assets:receivable:x") as AccountRow;
        const declared = declarations(files);
        expect(
            allSuggestions({
                row,
                form: toForm(row.name, row.entry),
                childrenOf: childrenIndex(rows),
                declared,
                app: "ledgeline",
                bankLinked: false,
                dismissed: [],
            })
        ).toEqual([]);
    });

    it("S6 and S7 for deferred revenue and a mortgage", () => {
        expect(rules("liabilities:deferred-revenue")).toContain("S6 kpi:deferred-revenue");
        expect(rules("liabilities:mortgage")).toContain("S7 bsterm:noncurrent");
    });

    it("S9 makes a net-zero transfers account a clearing account", () => {
        expect(rules("equity:transfers")).toContain("S9 clearing:");
    });
});

describe("tracker rules", () => {
    it("T1 offers Save as a tracker for an inferred check, as the primary action", () => {
        const [t1] = allSuggestions(input("habits:meditate"));
        expect(t1?.rule).toBe("T1");
        expect(t1?.value).toBe("check");
        expect(t1?.primary).toBe(true);
        expect(t1?.reason).toContain("64 virtual postings, every one of them 1");
    });

    it("T2, T3 and T4 fill in a tagged tracker", () => {
        expect(rules("fitness:run")).toEqual(["T2 unit:mi", "T3 better:", "T4 tags:type route shoes"]);
    });

    it("run in Reporter only", () => {
        expect(rules("habits:meditate", {app: "ledgeline"})).toEqual([]);
        expect(rules("fitness:run", {app: "ledgeline"})).toEqual([]);
    });
});

describe("cards", () => {
    it("drops what the user put aside, and shows at most three", () => {
        expect(suggestionsFor(input("expenses:software", {dismissed: [dismissKey("S1", "expenses:software")]})).map((s) => s.rule)).toEqual(["S8"]);
        expect(suggestionsFor(input("fitness:run")).length).toBeLessThanOrEqual(MAX_SUGGESTIONS);
    });

    it("counts S0 (posted to, never declared) toward the attention dot", () => {
        expect(attentionCount(input("gastos:food"))).toBe(2);
        expect(attentionCount(input("expenses:hosting"))).toBe(0);
    });
});
