import {describe, expect, it} from "vitest";
import {appleReceiptsWatch, FIXTURE_NOW, invoicesFetcher} from "./fixtures";
import {
    checkBooksPath,
    createBody,
    draftOf,
    emptyDraft,
    fileKindFor,
    hasErrors,
    hintCommand,
    isoSeconds,
    patchBody,
    sourceLine,
    sourceReads,
    validateDraft,
    watchSuggestions,
} from "./sourceModel";

describe("UNIT sync sourceModel checkBooksPath", () => {
    it("takes plain books-relative paths", () => {
        expect(checkBooksPath("imports/fetch/acme.largs")).toBeNull();
        expect(checkBooksPath("./imports/a.rules")).toBeNull();
        expect(checkBooksPath("bank.csv.rules")).toBeNull();
        expect(checkBooksPath("downloads\\card.csv")).toBeNull();
    });

    it("refuses absolute paths in every spelling", () => {
        for (const path of ["/Users/x/a.csv", "\\\\server\\share\\a.csv", "C:\\books\\a.csv", "c:/a.csv", "~/Downloads/a.csv", "file:///a.csv"]) {
            expect(checkBooksPath(path), path).toMatch(/inside your books folder/);
        }
    });

    it("refuses stepping out and hidden parts", () => {
        expect(checkBooksPath("../other/a.csv")).toMatch(/\.\./);
        expect(checkBooksPath("imports/../../a.csv")).toMatch(/\.\./);
        expect(checkBooksPath("imports\\..\\a.csv")).toMatch(/\.\./);
        expect(checkBooksPath(".git/config")).toMatch(/Hidden/);
        expect(checkBooksPath("imports/.secret/a.rules")).toMatch(/Hidden/);
    });

    it("allows globs only where asked", () => {
        expect(checkBooksPath("downloads/*.csv")).toMatch(/single file/);
        expect(checkBooksPath("downloads/*.csv", {glob: true})).toBeNull();
        expect(checkBooksPath("inbox/apple", {glob: true})).toBeNull();
    });

    it("says an empty field is required", () => {
        expect(checkBooksPath("   ")).toBe("Required.");
    });
});

describe("UNIT sync sourceModel draft", () => {
    it("checks only the fields the kind uses", () => {
        const fetcher = {...emptyDraft("fetcher", "2026.journal"), label: "Acme", recipe: "imports/acme.largs", rules: "acme.rules"};
        expect(validateDraft(fetcher)).toEqual({});
        const watch = {...emptyDraft("csv", "2026.journal"), label: "Card", watch: "downloads/*.csv", rules: "card.rules"};
        expect(validateDraft(watch)).toEqual({});
        const bad = validateDraft({...emptyDraft("fetcher", ""), recipe: "imports/acme.txt"});
        expect(Object.keys(bad).sort()).toEqual(["label", "recipe", "rules", "target"]);
        expect(bad.recipe).toMatch(/\.largs/);
        expect(hasErrors(bad)).toBe(true);
        expect(validateDraft({...watch, watch: "/tmp/*.csv"}).watch).toMatch(/books folder/);
    });

    it("sends only the kind's fields, trimmed", () => {
        const draft = {
            ...emptyDraft("apple-email", "2026.journal"),
            label: " Apple ",
            watch: " inbox/apple ",
            rules: "apple-receipts.csv.rules",
            recipe: "stale.largs",
        };
        expect(createBody(draft)).toEqual({
            kind: "apple-email",
            label: "Apple",
            watch: "inbox/apple",
            rules: "apple-receipts.csv.rules",
            target: "2026.journal",
            enabled: true,
        });
    });

    it("patches only what changed", () => {
        const source = invoicesFetcher();
        const draft = draftOf(source);
        expect(patchBody(source, draft)).toEqual({});
        expect(patchBody(source, {...draft, enabled: false, rules: "imports/rules/other.rules"})).toEqual({enabled: false, rules: "imports/rules/other.rules"});
        const watch = appleReceiptsWatch();
        expect(patchBody(watch, {...draftOf(watch), watch: "inbox/receipts"})).toEqual({watch: "inbox/receipts"});
    });
});

describe("UNIT sync sourceModel pickers", () => {
    it("asks for the right kind of file per field", () => {
        expect(fileKindFor("fetcher", "recipe")).toBe("largs");
        expect(fileKindFor("csv", "rules")).toBe("rules");
        expect(fileKindFor("csv", "watch")).toBe("csv");
        expect(fileKindFor("apple-email", "watch")).toBe("eml");
    });

    it("offers folders and globs before the files", () => {
        expect(watchSuggestions(["downloads/bank/1.csv", "downloads/bank/2.csv", "card.csv"], "csv")).toEqual([
            "downloads/bank",
            "downloads/bank/*.csv",
            "*.csv",
            "downloads/bank/1.csv",
            "downloads/bank/2.csv",
            "card.csv",
        ]);
        expect(watchSuggestions([], "eml")).toEqual([]);
    });
});

describe("UNIT sync sourceModel row", () => {
    it("says how the last run went", () => {
        expect(sourceLine(invoicesFetcher(), FIXTURE_NOW)).toMatch(/^Last run 7:12\sAM · 3 new$/);
        expect(sourceLine(appleReceiptsWatch(), FIXTURE_NOW)).toMatch(/^Paused · Last run 7:12\sAM · nothing new from 2 files · 1 warning$/);
        const fresh = {...invoicesFetcher(), lastRun: undefined, lastResult: undefined};
        expect(sourceLine(fresh, FIXTURE_NOW)).toBe("Not run yet");
    });

    it("reads what the kind reads", () => {
        expect(sourceReads(invoicesFetcher())).toBe("imports/fetch/acme-invoices.largs");
        expect(sourceReads(appleReceiptsWatch())).toBe("inbox/apple/*.eml");
    });

    it("takes ISO timestamps and nothing else", () => {
        expect(isoSeconds("2026-11-14T14:12:00.000Z")).toBe(Date.UTC(2026, 10, 14, 14, 12) / 1000);
        expect(isoSeconds("yesterday")).toBeNull();
        expect(isoSeconds(undefined)).toBeNull();
    });

    it("finds the command in a sign-in hint", () => {
        expect(hintCommand("ledgeline-fetcher auth add acme")).toBe("ledgeline-fetcher auth add acme");
        expect(hintCommand("Run `ledgeline-fetcher auth add acme` in a terminal.")).toBe("ledgeline-fetcher auth add acme");
        expect(hintCommand(undefined)).toBeNull();
        expect(hintCommand("  ")).toBeNull();
    });
});
