// The Commodities choice: its label, how the Include list's ticks and "only"
// edit it, and how a remembered one is read back. Invented commodities in the
// shape of the multi-currency fixture (rupees most used, dollar and euro cash,
// points, tokens, three stocks).

import {describe, expect, it} from "vitest";
import {CommodityChoiceError, EngineRefusalError} from "#lib/api/native.js";
import {
    AS_RECORDED,
    MARKET_VALUE_LABEL,
    canUntick,
    followRemembered,
    choiceLabel,
    choiceOffer,
    choiceNote,
    cleanCommodityChoice,
    commodityQuery,
    hiddenCount,
    includeAll,
    includedOf,
    isAsRecorded,
    isOnly,
    listKey,
    offersChoice,
    onlyThis,
    parseList,
    sameChoice,
    showsChoice,
    shownChoice,
    chosenIn,
    type ChosenQuery,
    storedChoice,
    toggleIncluded,
    withAtCost,
    withShowIn,
    type CommodityChoice,
} from "./commodityChoice";

const PRESENT = ["₹", "$", "€", "POINTS", "TOK", "AAPL", "SAP", "VTI"];

describe("UNIT commodityChoice — offering the control", () => {
    it("is offered only with two or more commodities", () => {
        expect(offersChoice({present: PRESENT, showIn: ["₹"], hasCosts: true})).toBe(true);
        expect(offersChoice({present: ["$", "AAPL"], showIn: ["$"], hasCosts: false})).toBe(true);
        expect(offersChoice({present: ["$"], showIn: [], hasCosts: false})).toBe(false);
        expect(offersChoice({present: [], showIn: [], hasCosts: false})).toBe(false);
        expect(offersChoice(undefined)).toBe(false);
        expect(offersChoice(null)).toBe(false);
    });

    it("stays shown under two commodities while the choice narrows or converts, so it can be undone", () => {
        const one = {present: ["$"], showIn: [], hasCosts: false};
        expect(showsChoice(one, AS_RECORDED)).toBe(false);
        expect(showsChoice(one, {showIn: null, atCost: false, only: ["$"]})).toBe(true);
        expect(showsChoice(null, {showIn: null, atCost: false, only: ["$"]})).toBe(false);
    });

    it("nothing chosen never brings it up by itself", () => {
        expect(showsChoice({present: ["$"], showIn: ["€"], hasCosts: false}, null)).toBe(false);
        expect(showsChoice({present: ["$", "€"], showIn: ["€"], hasCosts: false}, null)).toBe(true);
    });

    it("follows a view's own rule for offering it, which a narrowed choice still overrides", () => {
        const one = {present: ["$"], showIn: ["€"], hasCosts: false};
        expect(showsChoice(one, AS_RECORDED)).toBe(false);
        expect(showsChoice(one, AS_RECORDED, true)).toBe(true);
        const two = {present: ["$", "€"], showIn: [], hasCosts: false};
        expect(showsChoice(two, AS_RECORDED, false)).toBe(false);
        expect(showsChoice(two, {showIn: "€", atCost: false, except: []}, false)).toBe(true);
        expect(showsChoice(null, AS_RECORDED, true)).toBe(false);
    });
});

describe("UNIT commodityChoice — the workbook's note", () => {
    it("says nothing for As recorded, and names every commodity left out otherwise", () => {
        expect(choiceNote(AS_RECORDED)).toBe("");
        expect(choiceNote({showIn: "₹", atCost: true, except: ["POINTS", "TOK"]})).toBe("in ₹, at cost, without POINTS, TOK");
        expect(choiceNote({showIn: null, atCost: false, only: ["AAPL"]})).toBe("AAPL only");
        expect(choiceNote({showIn: null, atCost: false, except: [""]})).toBe("without bare numbers");
    });
});

describe("UNIT commodityChoice — the label is the state", () => {
    it("reads As recorded by default", () => {
        expect(choiceLabel(AS_RECORDED, PRESENT)).toBe("As recorded");
        expect(isAsRecorded(AS_RECORDED)).toBe(true);
    });

    it("names the unconverted choice as the view calls it", () => {
        // Net worth never lists stock symbols: its first choice is market value.
        expect(choiceLabel(AS_RECORDED, PRESENT, MARKET_VALUE_LABEL)).toBe("Market value");
        expect(choiceLabel({showIn: null, atCost: false, except: ["POINTS"]}, PRESENT, MARKET_VALUE_LABEL)).toBe("Market value · 1 hidden");
    });

    it("names the conversion, at cost and what is hidden, in that order", () => {
        expect(choiceLabel({showIn: "₹", atCost: false, except: []}, PRESENT)).toBe("In ₹");
        expect(choiceLabel({showIn: "₹", atCost: true, except: ["POINTS"]}, PRESENT)).toBe("In ₹ · at cost · 1 hidden");
        expect(choiceLabel({showIn: null, atCost: true, except: []}, PRESENT)).toBe("At cost");
        expect(choiceLabel({showIn: null, atCost: false, except: ["POINTS", "TOK"]}, PRESENT)).toBe("As recorded · 2 hidden");
    });

    it("names the one commodity an only choice keeps", () => {
        expect(choiceLabel({showIn: null, atCost: false, only: ["AAPL"]}, PRESENT)).toBe("As recorded · AAPL only");
        expect(choiceLabel({showIn: "$", atCost: false, only: ["AAPL", "VTI"]}, PRESENT)).toBe("In $ · 6 hidden");
        // Bare numbers have no symbol to show.
        expect(choiceLabel({showIn: null, atCost: false, only: [""]}, ["", "$"])).toBe("As recorded · bare numbers only");
    });

    it("counts only what the report holds: a remembered commodity that is gone hides nothing", () => {
        const choice: CommodityChoice = {showIn: null, atCost: false, except: ["GONE", "POINTS"]};
        expect(hiddenCount(choice, PRESENT)).toBe(1);
        expect(choiceLabel(choice, PRESENT)).toBe("As recorded · 1 hidden");
    });
});

describe("UNIT commodityChoice — editing", () => {
    it("Show in and At cost leave the Include list alone", () => {
        const choice: CommodityChoice = {showIn: null, atCost: false, except: ["POINTS"]};
        expect(withShowIn(choice, "€")).toEqual({showIn: "€", atCost: false, except: ["POINTS"]});
        expect(withAtCost(choice, true)).toEqual({showIn: null, atCost: true, except: ["POINTS"]});
    });

    it("unticking a row adds it to except, and ticking takes it back out", () => {
        const hidden = toggleIncluded(AS_RECORDED, "POINTS", PRESENT);
        expect(hidden).toEqual({showIn: null, atCost: false, except: ["POINTS"]});
        expect(includedOf(hidden, PRESENT)).not.toContain("POINTS");
        expect(toggleIncluded(hidden, "POINTS", PRESENT)).toEqual(AS_RECORDED);
    });

    it("'only' keeps one commodity and stores only, so a commodity added later stays out", () => {
        const only = onlyThis({showIn: "₹", atCost: true, except: ["TOK"]}, "$");
        expect(only).toEqual({showIn: "₹", atCost: true, only: ["$"]});
        expect(isOnly(only)).toBe(true);
        expect(includedOf(only, [...PRESENT, "NEW"])).toEqual(["$"]);
    });

    it("an only choice stays one as rows are ticked and unticked", () => {
        const two = toggleIncluded(onlyThis(AS_RECORDED, "$"), "€", PRESENT);
        expect(two).toEqual({showIn: null, atCost: false, only: ["$", "€"]});
        expect(toggleIncluded(two, "$", PRESENT)).toEqual({showIn: null, atCost: false, only: ["€"]});
    });

    it("never unticks the last included commodity", () => {
        const one = onlyThis(AS_RECORDED, "$");
        expect(canUntick(one, "$", PRESENT)).toBe(false);
        expect(toggleIncluded(one, "$", PRESENT)).toBe(one);
        const lastLeft: CommodityChoice = {showIn: null, atCost: false, except: PRESENT.slice(1)};
        expect(canUntick(lastLeft, "₹", PRESENT)).toBe(false);
        expect(toggleIncluded(lastLeft, "₹", PRESENT)).toBe(lastLeft);
        expect(canUntick(AS_RECORDED, "₹", PRESENT)).toBe(true);
    });

    it("a name the report lacks never counts as the last one kept", () => {
        // "only $ and GONE": $ is the one commodity this report still shows.
        const stale: CommodityChoice = {showIn: null, atCost: false, only: ["$", "GONE"]};
        expect(canUntick(stale, "$", PRESENT)).toBe(false);
        expect(toggleIncluded(stale, "$", PRESENT)).toBe(stale);
        const staleExcept: CommodityChoice = {showIn: null, atCost: false, except: ["GONE", ...PRESENT.slice(1)]};
        expect(canUntick(staleExcept, "₹", PRESENT)).toBe(false);
    });

    it("a name the report lacks can always go, and an only list left naming nothing is no narrowing", () => {
        const stale: CommodityChoice = {showIn: "€", atCost: false, only: ["$", "GONE"]};
        expect(canUntick(stale, "GONE", PRESENT)).toBe(true);
        expect(toggleIncluded(stale, "GONE", PRESENT)).toEqual({showIn: "€", atCost: false, only: ["$"]});
        const onlyGone: CommodityChoice = {showIn: "€", atCost: false, only: ["GONE"]};
        expect(canUntick(onlyGone, "GONE", PRESENT)).toBe(true);
        expect(toggleIncluded(onlyGone, "GONE", PRESENT)).toEqual({showIn: "€", atCost: false, except: []});
        // Ticking a name the report lacks back on, in an except list, takes it out of except.
        expect(toggleIncluded({showIn: null, atCost: false, except: ["GONE"]}, "GONE", PRESENT)).toEqual(AS_RECORDED);
    });

    it("'All' includes everything again, as except", () => {
        expect(includeAll({showIn: "€", atCost: true, only: ["SAP"]})).toEqual({showIn: "€", atCost: true, except: []});
    });

    it("follows a remembered choice only when it really changed", () => {
        const linked: CommodityChoice = {showIn: "€", atCost: false, except: []};
        // A reconnect: the same choice again, under a new object.
        expect(followRemembered(linked, AS_RECORDED, {showIn: null, atCost: false, except: []})).toBe(linked);
        const rupees: CommodityChoice = {showIn: "₹", atCost: false, except: []};
        expect(followRemembered(linked, AS_RECORDED, rupees)).toBe(rupees);
    });

    it("compares lists as sets", () => {
        expect(sameChoice({showIn: null, atCost: false, except: ["TOK", "POINTS"]}, {showIn: null, atCost: false, except: ["POINTS", "TOK"]})).toBe(true);
        expect(sameChoice({showIn: null, atCost: false, except: ["$"]}, {showIn: null, atCost: false, only: ["$"]})).toBe(false);
        expect(sameChoice(AS_RECORDED, {showIn: "₹", atCost: false, except: []})).toBe(false);
    });
});

describe("UNIT commodityChoice — lists", () => {
    it("spells a list sorted and deduplicated, and reads it back", () => {
        expect(listKey(["TOK", "POINTS", "TOK"])).toBe("POINTS,TOK");
        expect(parseList("POINTS,TOK")).toEqual(["POINTS", "TOK"]);
    });

    it("keeps the bare-number commodity, which is spelled as an empty entry", () => {
        expect(listKey(["", "$"])).toBe(",$");
        expect(parseList(",$")).toEqual(["", "$"]);
        expect(parseList("")).toEqual([""]);
    });
});

describe("UNIT commodityChoice — reading a remembered choice", () => {
    it("reads a whole choice as written", () => {
        expect(cleanCommodityChoice({showIn: "₹", atCost: true, except: ["POINTS"]})).toEqual({showIn: "₹", atCost: true, except: ["POINTS"]});
        expect(cleanCommodityChoice({showIn: null, atCost: false, only: ["AAPL"]})).toEqual({showIn: null, atCost: false, only: ["AAPL"]});
    });

    it('keeps Show in bare numbers: `""` is a commodity, and only null converts nothing', () => {
        const bare: CommodityChoice = {showIn: "", atCost: false, except: []};
        expect(cleanCommodityChoice(bare)).toEqual(bare);
        expect(cleanCommodityChoice({...bare, atCost: true, only: [""]})).toEqual({showIn: "", atCost: true, only: [""]});
        expect(commodityQuery(bare)).toEqual({value: null, valueIn: "", atCost: false, only: null, except: null});
    });

    it("falls back to As recorded for anything that is not a choice", () => {
        for (const raw of [undefined, null, 3, "₹", [], {}]) expect(cleanCommodityChoice(raw)).toEqual(AS_RECORDED);
    });

    it("drops unusable parts, keeping the rest", () => {
        expect(cleanCommodityChoice({showIn: 7, atCost: "yes", except: ["POINTS", 3, "POINTS", "a\u0007b"]})).toEqual({
            showIn: null,
            atCost: false,
            except: ["POINTS"],
        });
        // An empty `only` would include nothing: no narrowing at all.
        expect(cleanCommodityChoice({showIn: "€", atCost: true, only: [], except: ["TOK"]})).toEqual({showIn: "€", atCost: true, except: ["TOK"]});
        // `only` wins when both are written, as the engine reads a file.
        expect(cleanCommodityChoice({only: ["$"], except: ["TOK"]})).toEqual({showIn: null, atCost: false, only: ["$"]});
    });
});

describe("UNIT commodityChoice — nothing chosen", () => {
    const EUROS: CommodityChoice = {showIn: "€", atCost: false, except: []};

    it("shows the main money the engine answered with, or as recorded when there was none", () => {
        expect(shownChoice(null, "$")).toEqual({showIn: "$", atCost: false, except: []});
        expect(shownChoice(null, null)).toEqual(AS_RECORDED);
        expect(shownChoice(null, undefined)).toEqual(AS_RECORDED);
        expect(shownChoice(EUROS, "$")).toBe(EUROS);
        expect(shownChoice(AS_RECORDED, "$"), "a choice, not the default").toBe(AS_RECORDED);
    });

    it("is not As recorded, though both store no Show in", () => {
        expect(sameChoice(null, AS_RECORDED)).toBe(false);
        expect(sameChoice(null, null)).toBe(true);
        expect(followRemembered<CommodityChoice | null>(null, null, AS_RECORDED)).toBe(AS_RECORDED);
        expect(storedChoice(AS_RECORDED)).toEqual({...AS_RECORDED, asRecorded: true});
        expect(storedChoice(EUROS)).toBe(EUROS);
        expect(chosenIn(AS_RECORDED, true)).toBe(AS_RECORDED);
        expect(chosenIn(AS_RECORDED, undefined)).toBeNull();
        expect(chosenIn(EUROS, undefined)).toBe(EUROS);
    });
});

describe("UNIT commodityChoice — the engine query", () => {
    it("asks for the main money while nothing is chosen, leaving which to the engine", () => {
        expect(commodityQuery(null)).toEqual({value: "main", valueIn: null, atCost: false, only: null, except: null});
    });

    it("asks for the main money only where nothing chosen is possible: the other routes refuse it", () => {
        const chosen: ChosenQuery = commodityQuery(AS_RECORDED);
        expect(chosen.value).toBe("none");
        // @ts-expect-error -- a budget, a holding or a projection can't be asked for in it
        const refused: ChosenQuery = commodityQuery(null);
        expect(refused.value).toBe("main");
    });

    it("says value=none when nothing is converted, valueIn otherwise", () => {
        expect(commodityQuery(AS_RECORDED)).toEqual({value: "none", valueIn: null, atCost: false, only: null, except: null});
        expect(commodityQuery({showIn: "₹", atCost: true, except: []})).toEqual({value: null, valueIn: "₹", atCost: true, only: null, except: null});
    });

    it("sends whichever list the choice keeps, sorted", () => {
        expect(commodityQuery({showIn: null, atCost: false, except: ["TOK", "POINTS"]})).toMatchObject({except: "POINTS,TOK", only: null});
        expect(commodityQuery({showIn: null, atCost: false, only: ["€", "$"]})).toMatchObject({only: "$,€", except: null});
    });
});

describe("UNIT commodityChoice — a choice the engine refuses", () => {
    const OFFER = {present: ["$", "€"], showIn: ["$", "€"], hasCosts: false};
    const refused = new CommodityChoiceError("cannot show this report in '€': no price directive or cost connects any commodity on it to it");

    it("keeps the last good offer and says why, while the refusal is the newest answer", () => {
        expect(choiceOffer(OFFER, "error", refused)).toEqual({offer: OFFER, refusal: refused.message});
    });

    it("offers nothing but the choice itself when there is no good answer to read one off, so the control stays", () => {
        const {offer, refusal} = choiceOffer(null, "error", refused);
        expect(offer).toEqual({present: [], showIn: [], hasCosts: false});
        expect(refusal).toBe(refused.message);
        // Shown, since the refused choice is never As recorded.
        expect(showsChoice(offer, {showIn: "€", atCost: false, except: []})).toBe(true);
    });

    it("keeps the control through the reload a new choice starts, without the old sentence", () => {
        expect(choiceOffer(null, "loading", refused)).toEqual({offer: {present: [], showIn: [], hasCosts: false}, refusal: null});
    });

    it("leaves every other failure to the view: no offer to invent, nothing to say", () => {
        expect(choiceOffer(null, "error", new EngineRefusalError("unknown mode"))).toEqual({offer: null, refusal: null});
        expect(choiceOffer(OFFER, "error", new Error("boom"))).toEqual({offer: OFFER, refusal: null});
        expect(choiceOffer(undefined, "ready", null)).toEqual({offer: null, refusal: null});
    });
});
