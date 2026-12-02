// A posting amount's value in debit/credit terms, shared by the xlsx journal
// export (lib/export/journalXlsx.ts) and the journal list's Debit and Credit
// columns (lib/journal/legs.ts, plan 52 D6), so the screen and the file carry
// a priced amount the same way.

import {formatAmount, MAX_QUANTITY_DECIMALS, mul, neg, type Dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle} from "#lib/domain/types.js";

/** One posting amount's money: the value the debit/credit columns carry, and the as-written amount when they differ. */
export interface RowValue {
    commodity: string;
    qty: Dec;
    /** Set when the posting is priced (`10 AAPL @ $150`): the as-written amount, for the Quantity column. */
    quantity?: string;
}

/**
 * What a posting amount is worth in the debit/credit columns.
 *
 * A priced amount is carried at its cost, so a share purchase debits the
 * brokerage `$1,500.00` and credits the bank `$1,500.00` — a group that
 * balances, the way an accountant expects — with the `10 AAPL @ $150.00` it
 * came from kept in the Quantity column rather than lost. hledger stores a
 * total cost unsigned, so the sign comes from the amount.
 */
export function rowValue(amount: Amount, styleOf: (commodity: string) => AmountStyle): RowValue {
    if (amount.cost === undefined) return {commodity: amount.commodity, qty: amount.qty};
    const magnitude = amount.cost.per ? mul(amount.qty.m < 0n ? neg(amount.qty) : amount.qty, amount.cost.qty) : amount.cost.qty;
    const qty = amount.qty.m < 0n ? neg(magnitude) : magnitude;
    const costStyle = styleOf(amount.cost.commodity);
    const costText = formatAmount({commodity: amount.cost.commodity, qty: amount.cost.qty, style: costStyle}, MAX_QUANTITY_DECIMALS);
    const quantity = `${formatAmount(amount, MAX_QUANTITY_DECIMALS)} ${amount.cost.per ? "@" : "@@"} ${costText}`;
    return {commodity: amount.cost.commodity, qty, quantity};
}
