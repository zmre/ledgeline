// The suggestion rules (design README, "Suggestion rules") over an invented
// book shaped like the mockups' `data.js`. No real journal.
import {describe, expect, it} from "vitest";
import {declarations, mergedRows, setTag, toForm, type AccountRow} from "./model";
import {
    allSuggestions,
    attentionCount,
    childrenIndex,
    dismissKey,
    languagesText,
    MAX_SUGGESTIONS,
    suggestionsFor,
    typeOffers,
    type SuggestionInput,
} from "./suggestions";
import type {AccountEntry, AccountFile, AccountInfo, NameHint} from "./types";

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
        nameHint: null,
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
const CHILDREN = childrenIndex(ROWS, DECLARED);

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
                childrenOf: childrenIndex(rows, declared),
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

// S8 counts each parent's children once for all of them; this counts them again for every account, as the rule reads.
describe("S8 over many siblings", () => {
    const KEYS = ["issection", "bsgroup", "bsterm", "cfsection", "kpi"];
    function expected(rows: readonly AccountRow[], row: AccountRow): string | null {
        const others = rows.filter(
            (other) => other !== row && other.entry !== null && other.entry.tags.some((tag) => tag.name === "type" && tag.value === "X")
        );
        for (const key of KEYS) {
            if (others.length === 0 || row.entry?.tags.some((tag) => tag.name === key)) continue;
            const counts = new Map<string, string[]>();
            for (const other of others) {
                const value = other.entry?.tags.find((tag) => tag.name === key)?.value;
                if (value !== undefined) counts.set(value, [...(counts.get(value) ?? []), other.name]);
            }
            const best = [...counts].sort((a, b) => b[1].length - a[1].length)[0];
            if (best === undefined || best[1].length * 2 < others.length) continue;
            const who = others.length === 1 ? `${best[1][0]}, your` : `${best[1].length} of your ${others.length} other`;
            return `${key}:${best[0]} ${who}`;
        }
        return null;
    }

    it("finds what counting for each account finds, ties and all", () => {
        // A fixed sequence, so a failure is the same every run.
        let seed = 7;
        const pick = (n: number): number => {
            seed = (seed * 48271) % 2147483647;
            return seed % n;
        };
        let found = 0;
        for (let book = 0; book < 300; book += 1) {
            const accounts = Array.from({length: 1 + pick(7)}, (_, n) => {
                const tags: Record<string, string> = pick(5) === 0 ? {} : {type: pick(6) === 0 ? "A" : "X"};
                for (const key of KEYS.slice(0, 4)) if (pick(2) === 0) tags[key] = ["one", "two"][pick(2)] as string;
                return decl(`stuff:a${n}`, tags);
            });
            const files = [{...(FILES[0] as AccountFile), accounts}];
            const rows = mergedRows([], files, []).filter((row) => row.name !== "stuff");
            const declared = declarations(files);
            const childrenOf = childrenIndex(rows, declared);
            for (const row of rows.filter((r) => r.entry?.tags.some((tag) => tag.name === "type" && tag.value === "X"))) {
                const form = toForm(row.name, row.entry);
                const s8 = allSuggestions({row, form, childrenOf, declared, app: "ledgeline", bankLinked: false, dismissed: []}).find((s) => s.rule === "S8");
                const want = expected(rows, row);
                if (want === null) expect(s8).toBeUndefined();
                else {
                    found += 1;
                    expect(`${s8?.tag}:${s8?.value} ${s8?.reason}`.startsWith(want), `${want} / ${s8?.reason}`).toBe(true);
                }
            }
        }
        expect(found).toBeGreaterThan(100);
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

// A Spanish and German book with nothing declared, as the engine lists it:
// each account carries the engine's name hint. Invented names only.
describe("names that are types in another language", () => {
    const hint = (account: string, type: NameHint["type"], word: string, languages = ["Spanish"]): NameHint => ({account, type, word, languages});
    const files: AccountFile[] = [
        {
            journalId: "accounts.journal",
            label: "accounts.journal",
            revision: "r",
            writable: true,
            accounts: [decl("Aktiva", {type: "A"}), decl("Pasivo:Tarjeta", {type: "L"}), decl("salud", {track: "level"})],
        },
    ];
    const infos: AccountInfo[] = [
        info("Ingresos", {postings: 0, nameHint: hint("Ingresos", "R", "Ingresos")}),
        info("Ingresos:Consultoría", {nameHint: hint("Ingresos", "R", "Ingresos")}),
        info("Ingresos:Cursos", {nameHint: hint("Ingresos", "R", "Ingresos")}),
        info("Activo", {postings: 0, nameHint: hint("Activo", "A", "Activo", ["Spanish", "Portuguese"])}),
        info("Activo:Caja", {nameHint: hint("Activo:Caja", "C", "Caja")}),
        info("Gastos:Alquiler", {nameHint: hint("Gastos", "X", "Gastos")}),
        info("Aktiva:Girokonto", {type: "A", typeSource: "inherited", typeFrom: "Aktiva", nameHint: hint("Aktiva:Girokonto", "C", "Girokonto", ["German"])}),
        info("assets:Girokonto", {type: "A", typeSource: "name", nameHint: hint("assets:Girokonto", "C", "Girokonto", ["German"])}),
        info("Pasivo:Tarjeta", {type: "L", typeSource: "own", nameHint: hint("Pasivo", "L", "Pasivo")}),
        info("salud:Gastos", {nameHint: null}),
        info("Uscite:Note", {virtualOnly: true, nameHint: hint("Uscite", "X", "Uscite", ["Italian"])}),
    ];
    const rows = mergedRows([], files, infos);
    const declared = declarations(files);
    const at = (name: string, over: Partial<SuggestionInput> = {}): SuggestionInput => {
        const row = rows.find((r) => r.name === name) as AccountRow;
        return {
            row,
            form: toForm(name, row.entry),
            childrenOf: childrenIndex(rows, declared),
            declared,
            app: "ledgeline",
            bankLinked: false,
            dismissed: [],
            ...over,
        };
    };
    const cards = (name: string) => allSuggestions(at(name));

    it("S10 sets the type the word names, on the account it names, in place of S2", () => {
        const [s10, ...rest] = cards("Ingresos:Consultoría");
        expect(rest.map((s) => s.rule)).not.toContain("S2");
        expect(s10).toMatchObject({rule: "S10", tag: "type", value: "R", target: "Ingresos", title: "Set Ingresos to Revenue"});
        expect(s10?.reason).toContain("“Ingresos” is the Spanish word for revenue.");
        expect(s10?.reason).toContain("hledger reads only English names as types");
    });

    it("S10 on the named account itself writes there", () => {
        const [s10] = cards("Activo:Caja");
        expect(s10).toMatchObject({rule: "S10", value: "C", target: null, title: "Set the type to Cash"});
        expect(s10?.reason).toContain("a bank or cash account");
    });

    it("S10 corrects a type guessed from an English root, in place of S1", () => {
        const found = cards("assets:Girokonto");
        expect(found.map((s) => `${s.rule} ${s.value}`)).toEqual(["S10 C"]);
        expect(found[0]?.reason).toContain("Right now reports guess Asset from the name “assets”. The cash flow statement only counts Cash accounts as cash.");
    });

    it("S3 counts a declared asset named for cash in another language as cash", () => {
        const s3 = cards("Aktiva:Girokonto").find((s) => s.rule === "S3");
        expect(s3).toMatchObject({value: "C", target: null});
        expect(cards("Aktiva:Girokonto").map((s) => s.rule)).not.toContain("S10");
    });

    it("no card once a type is declared on or above it, for trackers, or for virtual-only accounts", () => {
        expect(cards("Pasivo:Tarjeta").map((s) => s.rule)).not.toContain("S10");
        expect(cards("salud:Gastos").map((s) => s.rule)).not.toContain("S10");
        expect(cards("Uscite:Note").map((s) => s.rule)).not.toContain("S10");
    });

    it("the form's own pick ends it", () => {
        const input = at("Activo:Caja");
        expect(allSuggestions({...input, form: setTag(input.form, "type", "A")}).map((s) => s.rule)).not.toContain("S10");
    });

    it("typeOffers lists each named account once, by name, and leaves out what is declared, put aside or not posted to", () => {
        const offers = typeOffers(rows, declared, []);
        expect(offers.map((o) => `${o.account} ${o.type}`)).toEqual(["Activo:Caja C", "Gastos X", "Ingresos R", "assets:Girokonto C"]);
        expect(offers.find((o) => o.account === "Ingresos")).toMatchObject({word: "Ingresos", languages: ["Spanish"]});
        expect(typeOffers(rows, declared, [dismissKey("S10", "Gastos")]).map((o) => o.account)).not.toContain("Gastos");
    });

    it("languagesText reads as prose", () => {
        expect(languagesText(["Spanish"])).toBe("Spanish");
        expect(languagesText(["Spanish", "Portuguese"])).toBe("Spanish or Portuguese");
        expect(languagesText(["a", "b", "c"])).toBe("a, b or c");
    });
});
