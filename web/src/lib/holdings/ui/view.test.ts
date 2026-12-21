import {describe, expect, it} from "vitest";
import {AS_RECORDED} from "#lib/components/commodityChoice.js";
import {dec, formatDec, type Dec, type MixedAmount} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {DEFAULT_PALETTE} from "#lib/format/palette.js";
import type {Holding, OtherHolding} from "#lib/holdings/types.js";
import {
    alsoHeld,
    EM_DASH,
    fitFontSize,
    formatGainPct,
    formatHeldCommodities,
    formatShares,
    formatUnitsWith,
    fromCostsNote,
    gainSplit,
    keepCurrenciesTogether,
    mixesCurrencies,
    otherCurrenciesNote,
    partitionShortPositions,
    offersHoldingsChoice,
    scopeSummary,
    PIE_OTHER,
    pieSlices,
    shortPositionNote,
    sortHoldings,
    sortOtherHoldings,
    unconvertedNote,
    untotaledBasisCount,
    type OtherSortKey,
    type SortKey,
} from "./view";

/** Priced holding with marketValue in whole dollars; `overrides` fills whichever other fields a test sorts on. */
function holding(symbol: string, marketValueDollars: number | null, overrides: Partial<Holding> = {}): Holding {
    const marketValue = marketValueDollars === null ? null : dec(BigInt(marketValueDollars) * 100n, 2);
    return {
        symbol,
        name: `${symbol} Inc.`,
        accounts: [],
        shares: dec(1n, 0),
        basis: null,
        firstBasisDate: null,
        price: null,
        marketValue,
        gain: null,
        gainPct: null,
        realised: null,
        ...overrides,
    };
}

const fmt = (v: Dec): string => `$${formatDec(v, {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: null})}`;

const SLOTS = DEFAULT_PALETTE.categorical.length;

describe("UNIT holdings view helpers", () => {
    describe("pieSlices", () => {
        it("keeps one named slice per priced holding with % shares summing to 100", () => {
            const slices = pieSlices([holding("AAPL", 75), holding("VTI", 25)], fmt, SLOTS);
            expect(slices.map((s) => s.symbol)).toEqual(["AAPL", "VTI"]);
            expect(slices.map((s) => s.share)).toEqual([75, 25]);
            expect(slices[0].formatted).toBe("$75.00");
        });

        it("excludes unpriced holdings entirely", () => {
            const slices = pieSlices([holding("AAPL", 100), holding("GLD", null)], fmt, SLOTS);
            expect(slices.map((s) => s.symbol)).toEqual(["AAPL"]);
            expect(slices[0].share).toBe(100);
        });

        it("folds the tail beyond maxNamed into one PIE_OTHER bucket that sums the tail exactly", () => {
            const holdings = [10, 9, 8, 7].map((v, i) => holding(`S${i}`, v));
            const slices = pieSlices(holdings, fmt, 2);
            expect(slices.map((s) => s.symbol)).toEqual(["S0", "S1", PIE_OTHER]);
            // What a click on each selects: the tail is every symbol folded into it.
            expect(slices.map((s) => s.symbols)).toEqual([["S0"], ["S1"], ["S2", "S3"]]);
            expect(slices[2].value).toBe(15);
            expect(slices[2].formatted).toBe("$15.00");
            expect(slices.reduce((acc, s) => acc + s.share, 0)).toBeCloseTo(100);
        });

        it("names every holding up to the palette's slot count before folding any", () => {
            const holdings = Array.from({length: SLOTS + 1}, (_, i) => holding(`S${i}`, 100 - i));
            const slices = pieSlices(holdings, fmt, SLOTS);
            expect(slices.slice(0, SLOTS).map((s) => s.symbol)).toEqual(holdings.slice(0, SLOTS).map((h) => h.symbol));
            expect(slices.map((s) => s.symbol)).toEqual([...holdings.slice(0, SLOTS).map((h) => h.symbol), PIE_OTHER]);
            expect(pieSlices(holdings.slice(0, SLOTS), fmt, SLOTS).some((s) => s.symbol === PIE_OTHER)).toBe(false);
        });

        it("returns no slices when nothing is priced", () => {
            expect(pieSlices([holding("GLD", null)], fmt, SLOTS)).toEqual([]);
        });
    });

    describe("formatShares", () => {
        it("keeps the quantity's own precision and trims trailing zeros", () => {
            expect(formatShares(dec(195000n, 4))).toBe("19.5"); // 19.5000
            expect(formatShares(dec(170n, 1))).toBe("17"); // 17.0
            expect(formatShares(dec(45n, 1))).toBe("4.5");
            expect(formatShares(dec(123456n, 2))).toBe("1,234.56");
        });

        // FE-6: a share count is not money. Under the 2-place MONEY cap these
        // read "0" and "1" next to a real dollar market value.
        it("does not round fractional units to cents", () => {
            expect(formatShares(dec(123456n, 8))).toBe("0.00123456"); // 0.00123456 BTC, was "0"
            expect(formatShares(dec(100123456n, 8))).toBe("1.00123456"); // was "1"
            expect(formatShares(dec(19999n, 3))).toBe("19.999"); // 19.999 units are not 20 units
        });

        it("caps at 8 places, rounding half away from zero, and keeps a sub-satoshi dust row readable", () => {
            expect(formatShares(dec(1999999995n, 10))).toBe("0.2"); // 0.1999999995 → 0.20000000 → trimmed
            expect(formatShares(dec(123456789n, 10))).toBe("0.01234568"); // 0.0123456789 rounds up at place 8
            expect(formatShares(dec(1n, 12))).toBe("0"); // below 1e-8: the short zero beats a row of zeros
        });
    });

    describe("formatGainPct", () => {
        it("formats with explicit sign and one decimal, em-dash for null", () => {
            expect(formatGainPct(21.256)).toBe("+21.3%");
            expect(formatGainPct(null)).toBe(EM_DASH);
        });

        // DRY-6: this was a second implementation of the insights dashboard's
        // `fmtSignedPct`, and the two disagreed on both of these. It now IS
        // that function, so these pin the single canonical rendering.
        it("uses the typographic minus U+2212, not an ASCII hyphen", () => {
            expect(formatGainPct(-3.44)).toBe("−3.4%");
            expect(formatGainPct(-3.44)).not.toBe("-3.4%");
        });

        it("leaves zero unsigned — '+0.0%' claimed a gain that did not happen", () => {
            expect(formatGainPct(0)).toBe("0.0%");
        });
    });

    describe("untotaledBasisCount", () => {
        it("counts displayed holdings with a null (no recorded) basis, 0 when all known", () => {
            const known = holding("VTI", 100, {basis: dec(2000n, 0)});
            const tainted = holding("GLD", 180); // factory default basis is null
            const unpricedTainted = holding("SLV", null); // unpriced AND null basis
            expect(untotaledBasisCount([known, tainted])).toBe(1);
            expect(untotaledBasisCount([known, holding("AAPL", 50, {basis: dec(500n, 0)})])).toBe(0);
            expect(untotaledBasisCount([tainted, unpricedTainted])).toBe(2);
            expect(untotaledBasisCount([])).toBe(0);
        });
    });

    describe("partitionShortPositions", () => {
        it("hides only the net-negative rows, preserving engine order in both halves", () => {
            const vti = holding("VTI", 5282, {shares: dec(17n, 0)});
            const tsla = holding("TSLA", -630, {shares: dec(-2n, 0)});
            const gld = holding("GLD", null, {shares: dec(5n, 0)});
            const {shown, hidden} = partitionShortPositions([vti, tsla, gld]);
            expect(shown.map((h) => h.symbol)).toEqual(["VTI", "GLD"]);
            expect(hidden.map((h) => h.symbol)).toEqual(["TSLA"]);
        });

        it("compares the exact mantissa, so a sub-unit short is still short", () => {
            // −0.5 sh: a float-free sign test (0.5 rounds to 0 under a 2dp display cap).
            const {shown, hidden} = partitionShortPositions([holding("FRC", -12, {shares: dec(-5n, 1)})]);
            expect(shown).toEqual([]);
            expect(hidden.map((h) => h.symbol)).toEqual(["FRC"]);
        });

        it("keeps everything when nothing is short", () => {
            const rows = [holding("VTI", 100, {shares: dec(1n, 0)}), holding("AAPL", 50, {shares: dec(2n, 0)})];
            expect(partitionShortPositions(rows).shown).toHaveLength(2);
            expect(partitionShortPositions(rows).hidden).toEqual([]);
            expect(partitionShortPositions([]).hidden).toEqual([]);
        });
    });

    describe("shortPositionNote", () => {
        it("is null when nothing is hidden, so the note never renders", () => {
            expect(shortPositionNote([], fmt)).toBeNull();
        });

        it("names the symbol and the exact value the totals still carry (singular)", () => {
            const note = shortPositionNote([holding("TSLA", -630, {shares: dec(-2n, 0)})], fmt);
            expect(note).toBe(
                "1 short position is hidden (TSLA): net shares are negative, so the opening purchase was likely never recorded. " +
                    "Its market value ($-630.00) is still counted in the totals above."
            );
        });

        it("pluralizes and sums exactly across several shorts", () => {
            const note = shortPositionNote([holding("TSLA", -630, {shares: dec(-2n, 0)}), holding("SHT", -70, {shares: dec(-1n, 0)})], fmt);
            expect(note).toContain("2 short positions are hidden (TSLA, SHT)");
            expect(note).toContain("the opening purchases were likely never recorded");
            expect(note).toContain("Their market value ($-700.00) is still counted in the totals above.");
        });

        it("drops the value clause when no hidden row is priced (it contributes nothing either way)", () => {
            const note = shortPositionNote([holding("SHT", null, {shares: dec(-1n, 0)})], fmt);
            expect(note).toContain("1 short position is hidden (SHT)");
            expect(note).toContain("No price is known for it, so it adds nothing to the totals.");
            expect(note).not.toContain("market value");
        });

        it("counts only the priced shorts toward the stated value", () => {
            const note = shortPositionNote([holding("TSLA", -630, {shares: dec(-2n, 0)}), holding("SHT", null, {shares: dec(-1n, 0)})], fmt);
            expect(note).toContain("Their market value ($-630.00) is still counted in the totals above.");
        });
    });

    describe("sortHoldings", () => {
        const symbols = (holdings: readonly Holding[], key: SortKey, dir: "asc" | "desc"): string[] => sortHoldings(holdings, key, dir).map((h) => h.symbol);

        it("sorts Dec columns exactly via cmp across mixed precisions", () => {
            // 10.00 vs 9.5 vs 100: numeric order, not string/mantissa order.
            const rows = [
                holding("AAA", null, {basis: dec(1000n, 2)}),
                holding("BBB", null, {basis: dec(95n, 1)}),
                holding("CCC", null, {basis: dec(100n, 0)}),
            ];
            expect(symbols(rows, "basis", "asc")).toEqual(["BBB", "AAA", "CCC"]);
            expect(symbols(rows, "basis", "desc")).toEqual(["CCC", "AAA", "BBB"]);
        });

        it("keeps nulls last in BOTH directions, null ties broken by symbol asc", () => {
            const rows = [holding("NUL2", null), holding("AAA", 10), holding("NUL1", null), holding("BBB", 20)];
            expect(symbols(rows, "marketValue", "asc")).toEqual(["AAA", "BBB", "NUL1", "NUL2"]);
            expect(symbols(rows, "marketValue", "desc")).toEqual(["BBB", "AAA", "NUL1", "NUL2"]);
        });

        it("compares name and symbol case-insensitively", () => {
            const rows = [holding("ZZZ", null, {name: "apple"}), holding("MMM", null, {name: "Banana"}), holding("AAA", null, {name: "CHERRY"})];
            expect(symbols(rows, "name", "asc")).toEqual(["ZZZ", "MMM", "AAA"]);
            expect(symbols(rows, "name", "desc")).toEqual(["AAA", "MMM", "ZZZ"]);
        });

        it("sorts gainPct numerically and ISO dates lexically (chronological)", () => {
            const rows = [
                holding("AAA", null, {gainPct: -3.5, firstBasisDate: "2025-06-01"}),
                holding("BBB", null, {gainPct: 12, firstBasisDate: "2024-12-31"}),
                holding("CCC", null, {gainPct: 2, firstBasisDate: "2025-01-02"}),
            ];
            expect(symbols(rows, "gainPct", "desc")).toEqual(["BBB", "CCC", "AAA"]);
            expect(symbols(rows, "firstBasisDate", "asc")).toEqual(["BBB", "CCC", "AAA"]);
        });

        it("reads price and priceDate from the nested price field, null when unpriced", () => {
            const rows = [
                holding("AAA", null, {price: {qty: dec(500n, 2), date: "2025-03-01", source: "directive"}}),
                holding("BBB", null, {price: {qty: dec(100n, 2), date: "2025-04-01", source: "cost"}}),
                holding("CCC", null),
            ];
            expect(symbols(rows, "price", "desc")).toEqual(["AAA", "BBB", "CCC"]);
            expect(symbols(rows, "priceDate", "asc")).toEqual(["AAA", "BBB", "CCC"]);
        });

        it("breaks equal keys by symbol asc and never mutates the input", () => {
            const rows = [holding("BBB", 10), holding("AAA", 10), holding("CCC", 10)];
            expect(symbols(rows, "marketValue", "desc")).toEqual(["AAA", "BBB", "CCC"]);
            expect(rows.map((h) => h.symbol)).toEqual(["BBB", "AAA", "CCC"]); // input untouched
        });
    });
});

// --- Other holdings --------------------------------------------------------

/** Units as a journal writes them: `1 HOUSE` (symbol on the right, spaced, no grouping). */
const UNIT_STYLE: AmountStyle = {side: "R", spaced: true, precision: 0, decimalPoint: ".", digitGroups: null};
const formatUnits = formatUnitsWith(() => UNIT_STYLE);

const mixed = (entries: [string, Dec][]): MixedAmount => new Map(entries);

/** Other holding with a value in whole dollars; `overrides` fills whichever other fields a test sorts on. */
function other(account: string, valueDollars: number | null, overrides: Partial<OtherHolding> = {}): OtherHolding {
    return {
        account,
        name: account.split(":").pop() ?? account,
        commodities: mixed([["$", dec(0n, 2)]]),
        value: valueDollars === null ? null : dec(BigInt(valueDollars) * 100n, 2),
        cost: null,
        change: null,
        changePct: null,
        ...overrides,
    };
}

describe("UNIT other-holdings view helpers", () => {
    describe("formatHeldCommodities", () => {
        it("prints a non-base commodity as written", () => {
            expect(formatHeldCommodities(mixed([["HOUSE", dec(1n, 0)]]), "$", formatUnits)).toBe("1 HOUSE");
        });

        it("is blank when the only commodity IS the base — the Value column already says it", () => {
            expect(formatHeldCommodities(mixed([["$", dec(1800000n, 2)]]), "$", formatUnits)).toBe("");
        });

        it("is blank for an empty amount, not the string 'undefined'", () => {
            expect(formatHeldCommodities(mixed([]), "$", formatUnits)).toBe("");
        });

        it("prints the base alongside a real unit rather than hiding half the balance", () => {
            const held = mixed([
                ["HOUSE", dec(1n, 0)],
                ["$", dec(500n, 2)],
            ]);
            expect(formatHeldCommodities(held, "$", formatUnits)).toBe("1 HOUSE, 5 $");
        });

        it("follows the report's base, not a hardcoded dollar", () => {
            expect(formatHeldCommodities(mixed([["€", dec(100n, 2)]]), "€", formatUnits)).toBe("");
            expect(formatHeldCommodities(mixed([["€", dec(100n, 2)]]), "$", formatUnits)).toBe("1 €");
        });
    });

    describe("formatUnitsWith", () => {
        it("formats past the 2-place money cap — a unit count is not cents", () => {
            const precise = formatUnitsWith(() => ({...UNIT_STYLE, precision: 8}));
            // Under MAX_DISPLAY_DECIMALS this read "0 BTC" beside a real dollar value.
            expect(precise("BTC", dec(123456n, 8))).toBe("0.00123456 BTC");
        });

        it("asks the caller for a style per commodity", () => {
            const asked: string[] = [];
            const format = formatUnitsWith((commodity) => {
                asked.push(commodity);
                return UNIT_STYLE;
            });
            format("HOUSE", dec(1n, 0));
            expect(asked).toEqual(["HOUSE"]);
        });
    });

    describe("sortOtherHoldings", () => {
        const accounts = (rows: OtherHolding[], key: OtherSortKey, dir: "asc" | "desc"): string[] => sortOtherHoldings(rows, key, dir).map((h) => h.account);

        it("sorts Dec columns exactly, in both directions", () => {
            const rows = [other("a:one", 10), other("a:two", 30), other("a:three", 20)];
            expect(accounts(rows, "value", "desc")).toEqual(["a:two", "a:three", "a:one"]);
            expect(accounts(rows, "value", "asc")).toEqual(["a:one", "a:three", "a:two"]);
        });

        it("keeps nulls last in BOTH directions, null ties broken by account asc", () => {
            const rows = [other("z:nul", null), other("a:aaa", 10), other("b:nul", null), other("c:bbb", 20)];
            expect(accounts(rows, "value", "asc")).toEqual(["a:aaa", "c:bbb", "b:nul", "z:nul"]);
            expect(accounts(rows, "value", "desc")).toEqual(["c:bbb", "a:aaa", "b:nul", "z:nul"]);
        });

        it("compares name and account case-insensitively", () => {
            const rows = [other("z:c", null, {name: "apple"}), other("m:b", null, {name: "Banana"}), other("a:a", null, {name: "CHERRY"})];
            expect(accounts(rows, "name", "asc")).toEqual(["z:c", "m:b", "a:a"]);
            expect(accounts(rows, "account", "asc")).toEqual(["a:a", "m:b", "z:c"]);
        });

        it("sorts changePct numerically", () => {
            const rows = [other("a", null, {changePct: -3.5}), other("b", null, {changePct: 12}), other("c", null, {changePct: 2})];
            expect(accounts(rows, "changePct", "desc")).toEqual(["b", "c", "a"]);
        });

        it("breaks equal keys by ACCOUNT — two assets may share a name: tag — and never mutates the input", () => {
            const rows = [other("b:home", 10, {name: "Home"}), other("a:home", 10, {name: "Home"}), other("c:home", 10, {name: "Home"})];
            expect(accounts(rows, "value", "desc")).toEqual(["a:home", "b:home", "c:home"]);
            expect(rows.map((h) => h.account)).toEqual(["b:home", "a:home", "c:home"]); // input untouched
        });
    });
});

describe("UNIT holdings/ui/view — the folded scope bar's line", () => {
    const scope = (accounts: string[], mode: "include" | "exclude" = "include") => ({
        accounts: new Set(accounts),
        mode,
        asOf: "2026-11-13",
        gainPeriod: "all" as const,
        holdings: new Set<string>(),
        commodities: AS_RECORDED,
    });

    it.each<[string[], "include" | "exclude", string]>([
        [[], "include", "All accounts · All time · as of 2026-11-13"],
        [[], "exclude", "All accounts · All time · as of 2026-11-13"],
        [["assets:broker"], "include", "Only assets:broker · All time · as of 2026-11-13"],
        [["b", "a"], "exclude", "All except 2 accounts · All time · as of 2026-11-13"],
    ])("%j %s reads %j", (accounts, mode, line) => {
        expect(scopeSummary(scope(accounts, mode), "All time")).toBe(line);
    });

    it("names the holdings filter when one is set", () => {
        expect(scopeSummary({...scope([], "include"), holdings: new Set(["VTI"])}, "1 month")).toBe("All accounts · charting VTI · 1 month · as of 2026-11-13");
        expect(scopeSummary({...scope([], "include"), holdings: new Set(["VTI", "AAPL"])}, "1 month")).toBe(
            "All accounts · charting 2 holdings · 1 month · as of 2026-11-13"
        );
    });

    it("names a Commodities choice other than As recorded, when the control is offered", () => {
        const offer = {present: ["$", "€"], showIn: ["$", "€"], hasCosts: false};
        const inEuro = {...scope([], "include"), commodities: {showIn: "€", atCost: false, except: []}};
        expect(scopeSummary(inEuro, "1 month", offer)).toBe("All accounts · In € · 1 month · as of 2026-11-13");
        expect(scopeSummary(scope([], "include"), "1 month", offer)).toBe("All accounts · 1 month · as of 2026-11-13");
        // Before the report lands there is no offer to name it against.
        expect(scopeSummary(inEuro, "1 month")).toBe("All accounts · 1 month · as of 2026-11-13");
        // A tab in one currency that can be shown in the book's other money.
        expect(scopeSummary(inEuro, "1 month", {present: ["$"], showIn: ["€"], hasCosts: false})).toBe("All accounts · In € · 1 month · as of 2026-11-13");
    });

    it("offers the Commodities control for two currencies, or for one with another to show it in", () => {
        expect(offersHoldingsChoice(null)).toBe(false);
        expect(offersHoldingsChoice({present: ["$"], showIn: [], hasCosts: false})).toBe(false);
        expect(offersHoldingsChoice({present: ["$"], showIn: ["€"], hasCosts: false})).toBe(true);
        expect(offersHoldingsChoice({present: ["$", "€"], showIn: [], hasCosts: false})).toBe(true);
        expect(offersHoldingsChoice({present: ["$", "€"], showIn: ["€"], hasCosts: false})).toBe(true);
    });
});

describe("UNIT holdings/ui/view — a stat value's font size", () => {
    it("shrinks with the text's length between the bounds", () => {
        expect(fitFontSize("$1.00")).toBe("clamp(0.5rem, 32.26cqi, 1.875rem)");
        expect(fitFontSize("$12,345,678.90")).toBe("clamp(0.5rem, 11.52cqi, 1.875rem)");
        // Very short text is capped like four characters.
        expect(fitFontSize("—")).toBe(fitFontSize("1234"));
    });
});

describe("UNIT holdings/ui/view — currencies", () => {
    const fmt = (v: Dec, commodity = "$"): string =>
        `${commodity}${formatDec(v, {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]})}`;

    it("keeps each currency's rows together, in the engine's order of currencies, and the sort within each", () => {
        const engine = [
            {id: "a", currency: "$"},
            {id: "b", currency: "€"},
            {id: "c", currency: "$"},
        ];
        const sorted = [engine[1], engine[2], engine[0]];
        expect(keepCurrenciesTogether(sorted, engine).map((row) => row.id)).toEqual(["c", "a", "b"]);
        // One currency: the sort stands as it is.
        expect(keepCurrenciesTogether([engine[2], engine[0]], [engine[0], engine[2]]).map((row) => row.id)).toEqual(["c", "a"]);
        expect(mixesCurrencies(engine)).toBe(true);
        expect(mixesCurrencies([engine[0], engine[2]])).toBe(false);
    });

    it("splits a converted gain, signed, and says nothing without both parts", () => {
        expect(gainSplit(dec(2200, 2), dec(-340, 2), fmt)?.text).toBe("price +$22.00 · FX $-3.40");
        expect(gainSplit(null, null, fmt)).toBeNull();
        expect(gainSplit(undefined, dec(1, 0), fmt)).toBeNull();
    });

    it("names the other currencies' holdings and what they are worth", () => {
        const totals = (cents: number) => ({marketValue: dec(cents, 2), basis: null, gain: null, gainPct: null, realised: null});
        const groups = [
            {currency: "$", totals: totals(335000)},
            {currency: "€", totals: totals(36000)},
        ];
        expect(otherCurrenciesNote(groups, "$", fmt)).toBe("The tiles, pie and chart count only the holdings in $. Also held: €360.00.");
        expect(otherCurrenciesNote(groups.slice(0, 1), "$", fmt)).toBeNull();
        expect(otherCurrenciesNote(undefined, "$", fmt)).toBeNull();
        const other = [{currency: "$", totals: {value: dec(2000000, 2), cost: null, change: null, changePct: null}}];
        expect(otherCurrenciesNote(other, "€", fmt, "The chart counts")).toBe("The chart counts only the holdings in €. Also held: $20,000.00.");
    });

    it("gives the Insights header each other currency's market value, so a folded panel still says it", () => {
        const totals = (cents: number) => ({marketValue: dec(cents, 2), basis: null, gain: null, gainPct: null, realised: null});
        const groups = [
            {currency: "$", totals: totals(335000)},
            {currency: "€", totals: totals(36000)},
            {currency: "₹", totals: totals(100000)},
        ];
        expect(alsoHeld(groups, "$", fmt)).toEqual(["€360.00", "₹1,000.00"]);
        expect(alsoHeld(groups.slice(0, 1), "$", fmt)).toEqual([]);
        expect(alsoHeld(undefined, "$", fmt)).toEqual([]);
    });

    it("names the currencies a Show in could not convert", () => {
        expect(unconvertedNote(["AUD"], "$")).toBe("No price converts AUD to $, so holdings in AUD stay in AUD, outside the $ totals.");
        expect(unconvertedNote(["AUD", "CHF", "JPY"], "$")).toBe(
            "No price converts AUD, CHF or JPY to $, so holdings in them stay as they are, outside the $ totals."
        );
        expect(unconvertedNote([], "$")).toBeNull();
        expect(unconvertedNote(["AUD"], null)).toBeNull();
    });

    it("names the rates read off a purchase", () => {
        expect(fromCostsNote([{commodity: "€", target: "$", date: "2026-03-02", price: dec(108, 2)}])).toBe(
            "Some amounts are converted at the rate a purchase implies, for want of a price: € in $, paid 2026-03-02."
        );
        expect(fromCostsNote([])).toBeNull();
    });

    it("sums hidden short positions per currency", () => {
        const short = (symbol: string, cents: number, currency: string): Holding => ({
            ...holding(symbol, null),
            shares: dec(-1, 0),
            marketValue: dec(cents, 2),
            currency,
        });
        expect(shortPositionNote([short("A", -100, "$"), short("B", -200, "€")], fmt)).toContain("market value ($-1.00, €-2.00)");
    });
});
