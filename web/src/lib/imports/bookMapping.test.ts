import {describe, expect, it} from "vitest";
import {
    accountProblem,
    answeredWith,
    findRows,
    groupDigits,
    heldAlready,
    kindChoices,
    KIND_WORDS,
    keptMapping,
    mapRows,
    namesInTree,
    newAccounts,
    openChecks,
    previewMapping,
    reconciledResult,
    reconciledWords,
    sameAmount,
    sharedNote,
    totalWords,
    withDigitsGrouped,
    withoutAccount,
    writtenMapping,
    yearsWords,
} from "./bookMapping";
import type {BookSource, QbKeepPlan, SourceKind} from "./importTypes";

const source = (name: string, over: Partial<BookSource> = {}): BookSource => ({
    name,
    role: "category",
    kind: "expense",
    group: "sure",
    check: null,
    description: null,
    entries: 3,
    firstDate: "2019-02-03",
    lastDate: "2025-06-07",
    total: "1234.50",
    account: `expenses:${name}`,
    answeredBy: null,
    statement: null,
    ...over,
});
const none: ReadonlySet<string> = new Set();

describe("UNIT bookMapping — rows", () => {
    it("puts a name where the engine does until it is answered", () => {
        const [row] = mapRows([source("Garden")], {}, none);
        expect(row).toMatchObject({section: "sure", kind: "expense", account: "expenses:Garden", settled: false, pending: false, sharedWith: []});
    });

    it("keeps an answered name in Please check, ticked, though the engine has moved it", () => {
        const [row] = mapRows([source("Garden", {answeredBy: "mapping"})], {Garden: {account: "expenses:yard"}}, new Set(["Garden"]));
        expect(row).toMatchObject({section: "check", account: "expenses:yard", settled: true});
        expect(openChecks([row])).toEqual([]);
    });

    it("has no account for a newly picked kind until the engine answers, and doesn't count that as unmapped", () => {
        const [row] = mapRows([source("Garden")], {Garden: {kind: "income"}}, none);
        expect(row).toMatchObject({kind: "income", account: null, pending: true});
        expect(withoutAccount([row])).toEqual([]);
        expect(withoutAccount(mapRows([source("Garden", {account: null})], {}, none))).toHaveLength(1);
    });

    it("takes a typed account's own word for what the name is", () => {
        const kindOf = (account: string, kind: SourceKind = "expense"): SourceKind | null =>
            mapRows([source("Garden", {kind})], {Garden: {account}}, none)[0].kind;
        expect(kindOf("income:plants")).toBe("income");
        expect(kindOf("assets:bank:garden", "bank")).toBe("bank");
        expect(kindOf("liabilities:garden", "bank")).toBe("other-liability");
        expect(kindOf("equity:transfers", "transfers")).toBe("transfers");
        // A name that starts with nothing known leaves the kind alone.
        expect(kindOf("garden")).toBe("expense");
    });

    it("says which names go to one account, whichever way they got there", () => {
        const rows = mapRows([source("Garden"), source("Yard"), source("Rent")], {Yard: {account: "expenses:Garden"}}, none);
        expect(rows.map((row) => row.sharedWith)).toEqual([["Yard"], ["Garden"], []]);
        expect(sharedNote(rows)).toBe("2 names become one account, expenses:Garden.");
        expect(sharedNote(mapRows([source("Garden")], {}, none))).toBeNull();
    });

    it("shows a name under the one above it, and in full when the one above isn't its own", () => {
        const rows = mapRows([source("Auto"), source("Auto:Fuel"), source("Autobus:Pass"), source("Home:Repairs:Roof")], {}, none);
        expect(namesInTree(rows)).toEqual([
            {label: "Auto", depth: 0},
            {label: "Fuel", depth: 1},
            {label: "Autobus:Pass", depth: 0},
            {label: "Home:Repairs:Roof", depth: 0},
        ]);
    });

    it("finds a name by itself, its account or what it is", () => {
        const rows = mapRows([source("Garden"), source("Wages", {kind: "income", account: "income:wages"})], {}, none);
        const found = (find: string): string[] => findRows(rows, find).map((row) => row.source.name);
        expect(found("gard")).toEqual(["Garden"]);
        expect(found("INCOME:")).toEqual(["Wages"]);
        expect(found("spending")).toEqual(["Garden"]);
        expect(found(" ")).toHaveLength(2);
    });

    it("handles 15,000 names without a pause", () => {
        const many = Array.from({length: 15_000}, (_, i) => source(`Name ${i}`, {account: `expenses:${i % 200}`}));
        const began = performance.now();
        expect(mapRows(many, {}, none)).toHaveLength(15_000);
        expect(performance.now() - began).toBeLessThan(2_000);
    });
});

describe("UNIT bookMapping — words", () => {
    it("never says equity, nor any other accounting word, to someone picking what a name is", () => {
        const said = Object.values(KIND_WORDS).flatMap(({label, meaning}) => [label, meaning]);
        for (const text of said) expect(text).not.toMatch(/equity|liabilit|asset|debit|ledger/i);
    });

    it("offers every kind once, the likely ones first, and plain equity only to a name that is it", () => {
        const forCategory = kindChoices({role: "category", kind: "expense"});
        expect(forCategory[0]).toBe("expense");
        expect(kindChoices({role: "account", kind: "bank"})[0]).toBe("bank");
        expect(new Set(forCategory).size).toBe(forCategory.length);
        expect(forCategory).not.toContain("equity");
        expect(kindChoices({role: null, kind: "equity"})).toContain("equity");
    });

    it("says a total the way its kind is thought of", () => {
        const said = (kind: SourceKind, total: string | null): string => totalWords({kind, source: {total}});
        expect(said("credit-card", "-1234.50")).toBe("you owe 1,234.50");
        expect(said("credit-card", "0.00")).toBe("nothing owed");
        expect(said("other-liability", "20.00")).toBe("20.00 in credit");
        expect(said("credit-card", "$-1234.50")).toBe("you owe $1,234.50");
        expect(said("credit-card", "-1234.50 EUR")).toBe("you owe 1,234.50 EUR");
        expect(said("income", "-88000.00")).toBe("88,000.00");
        expect(said("transfers", "0.00")).toBe("adds up to 0");
        expect(said("bank", "-12.00")).toBe("-12.00");
        expect(said("bank", null)).toBe("");
    });

    it("groups digits without touching the cents", () => {
        expect(groupDigits("-1234567.1234")).toBe("-1,234,567.1234");
        expect(groupDigits("999")).toBe("999");
        expect(yearsWords("2019-01-01", "2019-12-31")).toBe("2019");
        expect(yearsWords("2001-01-01", "2019-12-31")).toBe("2001 to 2019");
    });

    it("compares two figures however each is written", () => {
        expect(sameAmount("$1,234.50", "1234.50")).toBe(true);
        expect(sameAmount("$-5.00", "5.00")).toBe(false);
    });

    it("drops the account's name from its own row, and the question once it is answered", () => {
        const said = {sources: ["Checking"], message: "Checking: reconciled through 2025-05-31. Does that match your last statement?"};
        expect(reconciledWords(said, false)).toBe("Reconciled through 2025-05-31. Does that match your last statement?");
        expect(reconciledWords(said, true)).toBe("Reconciled through 2025-05-31.");
        expect(reconciledResult(said.message)).toBe("Checking: reconciled through 2025-05-31.");
    });

    it("groups the figures in a sentence, and leaves its years", () => {
        expect(withDigitsGrouped("Reconciled through Dec 26, 2025, balance -128909.25. In 2025. Then")).toBe(
            "Reconciled through Dec 26, 2025, balance -128,909.25. In 2025. Then"
        );
    });

    it("says what an earlier import brought in already", () => {
        const matches = (fresh: number, unchanged: number, conflictingTotal = 0) => ({new: fresh, unchanged, conflicting: [], conflictingTotal});
        expect(heldAlready(null)).toBeNull();
        expect(heldAlready(matches(9, 0))).toBeNull();
        expect(heldAlready(matches(1, 1508, 2))).toBe("1,510 are in your journal already, so 1 new one would be added.");
        expect(heldAlready(matches(0, 1509))).toContain("nothing new to import");
    });

    it("refuses an empty account name", () => {
        expect(accountProblem("  ")).toBe("Type an account name.");
        expect(accountProblem("expenses:garden")).toBeNull();
        expect(accountProblem("expenses:a  b")).not.toBeNull();
    });
});

describe("UNIT bookMapping — what is sent", () => {
    const sources = [source("Garden"), source("Rent", {answeredBy: "alias"}), source("Odd", {account: null})];

    it("lets a typed account correct the kind that was picked or guessed, and says so", () => {
        const names = [source("Fees", {kind: "transfers"}), source("Garden"), source("Plain", {kind: null})];
        const given = (answers: Parameters<typeof answeredWith>[0], name: string, account: string): unknown =>
            answeredWith(answers, names, [name], {account})[name];
        expect(given({Garden: {kind: "transfers"}}, "Garden", "expenses:fees")).toEqual({account: "expenses:fees", kind: "expense"});
        expect(given({}, "Fees", "expenses:fees")).toEqual({account: "expenses:fees", kind: "expense"});
        // One that fits stays as it was picked.
        expect(given({Garden: {kind: "transfers"}}, "Garden", "equity:between")).toEqual({account: "equity:between", kind: "transfers"});
        // Nothing to correct: the account is all there is to say.
        expect(given({}, "Garden", "expenses:beds")).toEqual({account: "expenses:beds"});
        expect(given({}, "Plain", "expenses:beds")).toEqual({account: "expenses:beds"});
        // Another kind asks for an account again.
        expect(answeredWith({Garden: {account: "expenses:beds"}}, names, ["Garden"], {kind: "income"})).toEqual({Garden: {kind: "income"}});
    });

    it("asks a preview with the answers alone, less any name the file has lost", () => {
        const answers = {Garden: {kind: "income" as const}, Gone: {account: "expenses:gone"}};
        expect(previewMapping(answers, new Set(["Garden"]))).toEqual({Garden: {kind: "income"}});
        expect(previewMapping(answers, null)).toHaveProperty("Gone");
    });

    it("writes every account the screen shows, leaving what the journal already settles", () => {
        expect(writtenMapping(sources, {})).toEqual({Garden: {account: "expenses:Garden"}});
        expect(writtenMapping(sources, {Rent: {account: "expenses:home"}, Garden: {kind: "income"}})).toEqual({
            Garden: {account: "expenses:Garden", kind: "income"},
            Rent: {account: "expenses:home"},
        });
    });

    it("sends the picked type over the suggested one, and nothing for an account with neither", () => {
        const account = (name: string, type: string | null) => ({
            source: name,
            name,
            parentOnly: false,
            type,
            typeSource: null,
            qbType: null,
            detailType: null,
            tags: [],
            note: "",
        });
        const plan = {
            accounts: [account("Till", "C"), account("Van", null), account("Fees", "X")],
            declared: [],
            aliased: 0,
            sanitized: [],
        } as unknown as QbKeepPlan;
        expect(keptMapping(plan, {Fees: "E"})).toEqual({Till: {account: "Till", type: "C"}, Fees: {account: "Fees", type: "E"}});
    });

    it("names the accounts an import adds once each", () => {
        const rows = mapRows([source("Garden"), source("Yard", {account: "expenses:Garden"}), source("Rent")], {}, none);
        expect(newAccounts(rows, ["expenses:Rent"])).toEqual(["expenses:Garden"]);
    });
});
