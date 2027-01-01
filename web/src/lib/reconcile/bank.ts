// What bank sync last heard from the bank for an account, as a suggestion for
// the statement's balance. Always shown with where it came from, and never used
// until it is chosen: a bank's balance of today is not a statement.

import {dec, neg, type Dec} from "#lib/domain/money.js";
import type {ISODate} from "#lib/domain/types.js";
import type {WireLinkedAccount} from "#lib/sync/types.js";

export interface BankBalance {
    date: ISODate;
    /** In the journal's own sign. */
    amount: Dec;
}

/** Exact decimal text (`-1032.18`) as a number, or null when it isn't one. */
function decimal(text: string): Dec | null {
    const match = /^([+-]?)(\d+)(?:\.(\d+))?$/.exec(text.trim());
    if (match === null) return null;
    const [, sign, whole, fraction = ""] = match;
    const digits = BigInt(whole + fraction);
    return dec(sign === "-" ? -digits : digits, fraction.length);
}

/**
 * The bank's own balance for `account`, or null when the bank sync has none.
 * Only in the journal's main currency: a link names no commodity, and a balance
 * must not be offered in the wrong one.
 */
export function bankBalanceOf(linked: readonly WireLinkedAccount[], account: string, commodity: string, main: string): BankBalance | null {
    if (commodity !== main) return null;
    const link = linked.find((candidate) => candidate.journalAccount === account && candidate.bankBalance !== null);
    if (link === undefined || link.bankBalance === null) return null;
    const amount = decimal(link.bankBalance.amount);
    if (amount === null) return null;
    // A bank that reports what is owed as a positive number is flipped by its link.
    return {date: link.bankBalance.date.slice(0, 10), amount: link.balanceSign === -1 ? neg(amount) : amount};
}
