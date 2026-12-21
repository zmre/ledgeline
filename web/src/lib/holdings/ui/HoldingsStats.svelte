<!-- Holdings stat tiles (style of BigNumbers): Market value |
     Cost basis | Unrealized gain $ | Unrealized gain % | Realized gain $ (basis
     parity: unrealized + realized is hledger's `bal --gain`; the
     realized total also counts positions sold out over the period, named in
     the tile's note). Cost basis & gain are
     PARTIAL totals — summed over the holdings that have the inputs, so a single
     cost-less/unpriced row no longer blanks the portfolio. A muted note names how
     many shown holdings were left out; a tile shows an em-dash only when its total
     is genuinely null (every shown holding excluded).

     The tiles are in one currency, the report's own: the page hands in that
     currency's totals, holdings and closed positions only. Under Show in,
     the unrealized gain tile names what the price and the exchange rate each
     did. -->
<script lang="ts">
    import {toNumber, type Dec} from "#lib/domain/money.js";
    import {signClass} from "#lib/format/sign.js";
    import type {ClosedPosition, GainPeriod, HoldingsReport, HoldingsTotals} from "#lib/holdings/types.js";
    import {gainWindowSuffix} from "./gainPeriod";
    import {EM_DASH, fitFontSize, formatGainPct, gainSplit, untotaledBasisCount} from "./view";

    let {
        totals,
        holdings,
        closed = [],
        format,
        gainPeriod = "all",
    }: {
        totals: HoldingsTotals;
        holdings: HoldingsReport["holdings"];
        /** Positions sold out over the period: their realized gain is in `totals.realised`. */
        closed?: readonly ClosedPosition[];
        /** Money in `commodity`, the report's base when absent. */
        format: (v: Dec, commodity?: string) => string;
        gainPeriod?: GainPeriod;
    } = $props();

    // Displayed holdings excluded from the partial basis/gain totals (no recorded basis) → the muted note; 0 hides it.
    const excludedCount = $derived(untotaledBasisCount(holdings));
    const excludedNote = $derived(
        excludedCount > 0 ? `Cost basis & gain exclude ${excludedCount} holding${excludedCount === 1 ? "" : "s"} with no recorded basis.` : null
    );

    // A windowed gain gets the window tag, so a YTD number isn't read as all-time.
    // Over a window the unrealized figure is the CHANGE in unrealized gain, and
    // what sales realized is beside it, as hledger's `holdings -b` splits them.
    const gainSuffix = $derived(gainWindowSuffix(gainPeriod));
    const gainLabel = $derived(`Unrealized gain${gainSuffix}`);
    const gainPctLabel = $derived(`Unrealized gain %${gainSuffix}`);
    const realisedLabel = $derived(`Realized gain${gainSuffix}`);
    /** The sold-out positions behind part of the realized total, named on hover. */
    const closedNote = $derived(
        closed.length === 0
            ? undefined
            : {
                  text: `incl. ${closed.length} sold out`,
                  tip: `Includes what sales realized on ${closed.length === 1 ? "a position" : "positions"} no longer held: ${closed
                      .map((position) => `${position.name} ${position.realised === null ? "unknown" : format(position.realised, position.currency)}`)
                      .join(", ")}.`,
                  testid: "realised-note",
              }
    );
    /** Under Show in: how much of the gain the price made and how much the exchange rate made. */
    const splitNote = $derived.by(() => {
        const split = gainSplit(totals.priceGain, totals.currencyGain, (v) => format(v));
        return split === null ? undefined : {...split, testid: "gain-split-note"};
    });

    interface Stat {
        label: string;
        value: string;
        valueClass: string;
        /** A short qualifier under the value, with a longer explanation on hover/focus. */
        note?: {text: string; tip: string; testid: string};
    }

    // A windowed Gain % is the change in UNREALIZED gain over the start value
    // plus the net cost added (hledger's UGain%), not a total return: sales are
    // in Realized gain, and the Performance line is time-weighted. The tile
    // says what it is measured against. The all-time figure is gain over cost
    // and needs no such note.
    const WINDOWED_GAIN_PCT = {
        text: "vs. start value + cost added",
        tip:
            "The change in unrealized gain over the value at the start plus the net cost you added during the period " +
            "(purchases, less the cost of what you sold). What sales made is in Realized gain. " +
            "The Performance chart is time-weighted and counts both, so the two differ when you bought or sold during the period.",
        testid: "gain-pct-note",
    };
    const stats: Stat[] = $derived([
        {label: "Market value", value: format(totals.marketValue), valueClass: ""},
        {label: "Cost basis", value: totals.basis === null ? EM_DASH : format(totals.basis), valueClass: ""},
        // The shared `signClass` handles null and zero itself. The local copy
        // this replaces took an already-computed `negative: boolean`, so a gain
        // of EXACTLY zero fell into its else-branch and was announced in success
        // green; it is now neutral, like every other zero in the app.
        {
            label: gainLabel,
            value: totals.gain === null ? EM_DASH : format(totals.gain),
            valueClass: signClass(totals.gain === null ? null : toNumber(totals.gain)),
            ...(splitNote === undefined ? {} : {note: splitNote}),
        },
        {
            label: gainPctLabel,
            value: formatGainPct(totals.gainPct),
            valueClass: signClass(totals.gainPct),
            ...(gainPeriod === "all" ? {} : {note: WINDOWED_GAIN_PCT}),
        },
        {
            label: realisedLabel,
            value: totals.realised === null ? EM_DASH : format(totals.realised),
            valueClass: signClass(totals.realised === null ? null : toNumber(totals.realised)),
            ...(closedNote === undefined ? {} : {note: closedNote}),
        },
    ]);
    /** One size for every tile, fitted to the longest value, so the four read as a set. */
    const valueSize = $derived(fitFontSize(stats.reduce((longest, stat) => (stat.value.length > longest.length ? stat.value : longest), "")));
</script>

<div class="flex flex-col gap-1" data-testid="holdings-stats-block">
    <!-- Two by two below `sm`, one row from `sm` up. Each tile is an
         inline-size container, so its value shrinks to the tile's width
         (`fitFontSize`) and, at the smallest size, wraps rather than spill. The
         dashed rules are drawn here: daisyUI's `stats` modifiers know rows
         and columns, not a grid. -->
    <div class="grid w-full grid-cols-2 rounded-box bg-base-200 sm:auto-cols-fr sm:grid-flow-col sm:grid-cols-none" data-testid="holdings-stats">
        {#each stats as stat, index (stat.label)}
            <div
                class={[
                    "@container stat min-w-0 border-dashed border-base-content/10 px-2 py-2 sm:px-4 sm:py-3",
                    index % 2 === 0 ? "border-e" : "border-e-0",
                    // Every tile above the last row of two gets the rule beneath it.
                    index < stats.length - (stats.length % 2 === 0 ? 2 : 1) ? "border-b" : "border-b-0",
                    "sm:border-b-0",
                    index < stats.length - 1 ? "sm:border-e" : "sm:border-e-0",
                ]}
            >
                <div class="stat-title text-xs whitespace-normal">{stat.label}</div>
                <div class="stat-value leading-tight [overflow-wrap:anywhere] whitespace-normal {stat.valueClass}" style:font-size={valueSize}>
                    {stat.value}
                </div>
                {#if stat.note}
                    <div class="stat-desc">
                        <span class="tooltip tooltip-bottom" data-tip={stat.note.tip}>
                            <button type="button" class="cursor-help" data-testid={stat.note.testid}>
                                {stat.note.text}
                            </button>
                        </span>
                    </div>
                {/if}
            </div>
        {/each}
    </div>
    {#if excludedNote !== null}
        <p class="px-4 text-xs text-muted" data-testid="holdings-basis-note">{excludedNote}</p>
    {/if}
</div>
