import {describe, expect, it} from "vitest";
import {alikeWords, answerWords, joinedResult, partOffer, sameOffer, sameResult, transferOffer} from "./bookSame";

describe("UNIT bookSame", () => {
    it("says what happens to one, and to several", () => {
        expect(sameOffer(1)).toContain("One new entry looks like one you have already, so it isn't added.");
        expect(sameOffer(1200)).toContain("1,200 new entries look like ones you have already, so they aren't added.");
        expect(transferOffer(1)).toContain("One new entry may be the other side of a transfer you have already. It is added,");
        expect(transferOffer(2)).toContain("2 new entries may be the other side of a transfer you have already. They are added,");
        expect(partOffer(1)).toContain("One new entry has a line like one of yours. It is added,");
        expect(partOffer(2)).toContain("2 new entries have a line like one of yours. They are added,");
    });

    it("names what two entries share", () => {
        expect(alikeWords(["amount"])).toBe("Same amount");
        expect(alikeWords(["payee", "date", "amount"])).toBe("Same payee, date and amount");
        expect(alikeWords(["transfer"])).toBe("Perhaps the two sides of one transfer");
    });

    it("says what each answer does to the user's own entry", () => {
        const ifSame = "Yours gets a line, assets:savings $100.00.";
        expect(answerWords({ifSame}, false)).toBe(ifSame);
        expect(answerWords({ifSame}, true)).toBe(`Ticked, it is added and yours stays as it is. Cleared: ${ifSame}`);
        expect(answerWords({ifSame: ""}, true)).toBe("");
    });

    it("says nothing after an import that left none out", () => {
        expect(sameResult(0)).toBeNull();
        expect(sameResult(3)).toContain("3 entries weren't added");
        expect(joinedResult(0)).toBeNull();
        expect(joinedResult(1)).toBe("1 transfer was joined with its other side.");
        expect(joinedResult(2)).toBe("2 transfers were joined with their other sides.");
    });
});
