// The journal footer's debit and credit totals, shown while the
// table draws Debit and Credit columns: what to say and which figures to show.
// The figures are the engine's (`debitCredit` in `/api/journal/summary`); this
// only labels them and works out the net.

import {sub} from "#lib/domain/money.js";
import type {Amount} from "#lib/domain/types.js";
import type {DebitCreditTotal} from "#lib/journalView/types.js";

/** One commodity's line: "Debits $X · Credits $Y", and the net when it is not zero. */
export interface DebitCreditLine {
    commodity: string;
    debit: Amount;
    credit: Amount;
    /** Debits minus credits, unsigned, on the side it falls; null when they are equal. */
    net: {side: "Dr" | "Cr"; amount: Amount} | null;
}

export interface DebitCreditFooter {
    /** "Totals", or "Totals for a, b" when the account filter narrows what is counted. */
    label: string;
    lines: DebitCreditLine[];
}

/**
 * The footer's debit and credit block for `totals` under the account
 * selection `accounts`, or null when there is nothing to total.
 */
export function debitCreditFooter(totals: readonly DebitCreditTotal[], accounts: ReadonlySet<string>): DebitCreditFooter | null {
    if (totals.length === 0) return null;
    const label = accounts.size === 0 ? "Totals" : `Totals for ${[...accounts].sort().join(", ")}`;
    const lines = totals.map(({commodity, style, debit, credit}): DebitCreditLine => {
        const net = sub(debit, credit);
        const amount = (qty: Amount["qty"]): Amount => ({commodity, qty, style});
        return {
            commodity,
            debit: amount(debit),
            credit: amount(credit),
            net: net.m === 0n ? null : net.m > 0n ? {side: "Dr", amount: amount(net)} : {side: "Cr", amount: amount(sub(credit, debit))},
        };
    });
    return {label, lines};
}
