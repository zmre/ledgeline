// How the reconcile page says a period, an account and an amount.

import {neg, isZero, type Dec} from "#lib/domain/money.js";
import type {AmountStyle, ISODate} from "#lib/domain/types.js";
import {fmt} from "#lib/format/amounts.js";
import {shortDay} from "#lib/format/dates.js";
import {titleCase} from "#ui/accounts/model.js";

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const lastDay = (year: number, month: number): number => new Date(Date.UTC(year, month, 0)).getUTCDate();

function parts(iso: ISODate): {year: number; month: number; day: number; name: string} {
    const [year, month, day] = iso.split("-").map(Number);
    return {year, month, day, name: MONTHS[month - 1] ?? iso};
}

/** `2026-03-31` → "March 31" this year, else "March 31, 2025". */
export function longDay(iso: ISODate, today: ISODate): string {
    const {year, day, name} = parts(iso);
    return iso.slice(0, 4) === today.slice(0, 4) ? `${name} ${day}` : `${name} ${day}, ${year}`;
}

/** What to call the statement that ends on `iso`: "March" when it ends with the month, else "The Mar 12 statement". */
export function periodName(iso: ISODate, today: ISODate): string {
    const {year, month, day, name} = parts(iso);
    if (day !== lastDay(year, month)) return `The ${shortDay(iso, today)} statement`;
    return iso.slice(0, 4) === today.slice(0, 4) ? name : `${name} ${year}`;
}

/** `periodName` inside a sentence. */
export function periodInline(iso: ISODate, today: ISODate): string {
    const name = periodName(iso, today);
    return name.startsWith("The ") ? `t${name.slice(1)}` : name;
}

/** An account the way a person says it: its last part. */
export const accountName = (account: string): string => titleCase(account);

export const plural = (n: number, one: string, many = `${one}s`): string => `${n.toLocaleString("en-US")} ${n === 1 ? one : many}`;

/** `quantity`, in the journal's sign, the way the statement prints it: money owed is positive on a card. */
export const asPrinted = (quantity: Dec, owed: boolean): Dec => (owed && !isZero(quantity) ? neg(quantity) : quantity);

/** Money in the journal's own style. */
export type Money = (quantity: Dec) => string;

export const moneyOf =
    (commodity: string, styles: ReadonlyMap<string, AmountStyle>): Money =>
    (quantity) =>
        fmt(commodity, quantity, styles);

/** Without the sign, for "off by $5.00". */
export const size = (quantity: Dec): Dec => (quantity.m < 0n ? neg(quantity) : quantity);

/** The engine's reason for refusing, which it writes to follow a colon, as a sentence of its own. */
export function asSentence(reason: string): string {
    const said = reason.replace(/^nothing was written: /, "");
    return `${said.slice(0, 1).toUpperCase()}${said.slice(1)}${/[.!?]$/.test(said) ? "" : "."}`;
}
