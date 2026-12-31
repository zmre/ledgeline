import {describe, expect, it} from "vitest";
import {alikeWords, sameOffer, sameResult} from "./bookSame";

describe("UNIT bookSame", () => {
    it("says what happens to one, and to several", () => {
        expect(sameOffer(1)).toContain("One new entry looks like one you have already, so it isn't added.");
        expect(sameOffer(1200)).toContain("1,200 new entries look like ones you have already, so they aren't added.");
    });

    it("names what two entries share", () => {
        expect(alikeWords(["amount"])).toBe("Same amount");
        expect(alikeWords(["payee", "date", "amount"])).toBe("Same payee, date and amount");
    });

    it("says nothing after an import that left none out", () => {
        expect(sameResult(0)).toBeNull();
        expect(sameResult(3)).toContain("3 entries weren't added");
    });
});
