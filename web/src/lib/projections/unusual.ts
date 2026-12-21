// How the list says a rule looks out of line with the journal's recent
// history: the short pill on a posting, and the sentence behind it.
//
// The verdicts are the engine's (`Projection.unusual`); nothing here decides
// what is unusual. This module only words them and finds the one a posting
// carries. Pure, so the wording is tested without a mount.

import {accountMatches} from "#lib/domain/accounts.js";
import {toNumber} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {amountText} from "./entryText";
import type {UnusualAmount} from "./types";

/** How many times the usual monthly figure the projection is: always positive. */
export function unusualRatio(verdict: UnusualAmount): number {
    const usual = Math.abs(toNumber(verdict.usual));
    return usual === 0 ? Infinity : Math.abs(toNumber(verdict.projected)) / usual;
}

/** `10×`, `3.4×`: one decimal below ten, whole numbers from there. */
function times(ratio: number): string {
    if (!Number.isFinite(ratio)) return "many times";
    return ratio >= 10 ? `${Math.round(ratio).toLocaleString("en-US")}×` : `${(Math.round(ratio * 10) / 10).toString()}×`;
}

/** `8%`, never `0%`: a projection a thousandth of the usual still says something is there. */
function percent(ratio: number): string {
    const whole = Math.round(ratio * 100);
    return whole < 1 ? "under 1%" : `${whole}%`;
}

/** The pill's words: `10× usual`, `8% of usual`, `sign reversed`, `2 rules, 2× usual`. */
export function unusualLabel(verdict: UnusualAmount): string {
    switch (verdict.kind) {
        case "high":
            return `${times(unusualRatio(verdict))} usual`;
        case "low":
            return `${percent(unusualRatio(verdict))} of usual`;
        case "reversed":
            return "sign reversed";
        case "doubled":
            return `${verdict.groups.length} rules, ${times(unusualRatio(verdict))} usual`;
    }
}

/** "the last 12 months", "the last month". */
function span(months: number): string {
    return months === 1 ? "the last month" : `the last ${months} months`;
}

/**
 * The sentence behind the pill: what the scenario projects through the
 * account each month, and what the journal averaged. Both figures are monthly
 * whatever the rule's period, so a yearly rule reads as a twelfth of its
 * amount.
 */
export function unusualSentence(verdict: UnusualAmount, styles: ReadonlyMap<string, AmountStyle>): string {
    const projected = amountText(verdict.commodity, verdict.projected, styles);
    const usual = amountText(verdict.commodity, verdict.usual, styles);
    const head = `Projected ${projected} a month through ${verdict.account}`;
    if (verdict.kind === "reversed") {
        return `${head}, but over ${span(verdict.months)} it only moved the other way (${usual} a month). Check the sign: hledger writes income negative and spending positive.`;
    }
    if (verdict.kind === "doubled") {
        return `${head} across ${verdict.groups.length} rules; over ${span(verdict.months)} it averaged ${usual} a month. At least two of those rules come close to that on their own: is one a copy of another?`;
    }
    return `${head}; over ${span(verdict.months)} it averaged ${usual} a month.`;
}

/**
 * The verdict a posting to `account` in rule `group` carries: one that names
 * the rule, on the account itself or the nearest parent the engine checked.
 * A parent's verdict counts the rule in when its posting is on a child
 * (`expenses:housing` over `expenses:housing:rent`), so the pill goes there
 * rather than leaving the rule under the Unusual chip with nothing on it.
 *
 * `commodity` is the posting's own, so a dollar verdict stays off the euro
 * line of the same account; null (the counter line, which balances every
 * commodity the rule moves) takes a verdict in any.
 */
export function unusualFor(verdicts: readonly UnusualAmount[], group: string, account: string | null, commodity: string | null = null): UnusualAmount | null {
    if (account === null) return null;
    const name = account.trim();
    const covering = verdicts.filter(
        (verdict) => verdict.groups.includes(group) && accountMatches(verdict.account, name) && (commodity === null || verdict.commodity === commodity)
    );
    return covering.reduce<UnusualAmount | null>((best, verdict) => (best === null || verdict.account.length > best.account.length ? verdict : best), null);
}

/**
 * What the notice above the readings lists: the verdicts naming a rule still
 * in the scenario (`groups`), each account and commodity once. The engine
 * judges an account's money in and money out apart, so one account can carry
 * two verdicts of one kind (a card's charges and its payments both high); the
 * notice names the account once, with its first.
 */
export function noticeVerdicts(verdicts: readonly UnusualAmount[], groups: ReadonlySet<string>): UnusualAmount[] {
    const seen = new Set<string>();
    return verdicts.filter((verdict) => {
        if (!verdict.groups.some((group) => groups.has(group))) return false;
        const key = `${verdict.account}|${verdict.commodity}`;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
    });
}
