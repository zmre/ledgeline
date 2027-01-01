// "Probably the same": new entries of a file that look like ones the journal
// has from somewhere else, typed by hand or read from a bank. They aren't added
// unless the user says that one is another transaction. And new entries that may
// be the other side of a transfer the journal has, or have an entry the user typed
// in them: those are added unless the user says that they are the same.

import {counted} from "./bookMapping";
import type {SimilarEntry} from "./importTypes";

/** What it means, over the list. */
export function sameOffer(count: number): string {
    return count === 1
        ? "One new entry looks like one you have already, so it isn't added. Yours stays, and the next import will know it. If it is a different transaction, tick it to add it."
        : `${counted(count, "new entry", "new entries")} look like ones you have already, so they aren't added. Yours stay, and the next import will know them. Tick any that is a different transaction to add it.`;
}

/** The two may be one transfer, seen from each of its accounts. */
export const isTransfer = ({same}: Pick<SimilarEntry, "same">): boolean => same.includes("transfer");

/** What it means that some of them may be the other side of a transfer. */
export function transferOffer(count: number): string {
    return count === 1
        ? "One new entry may be the other side of a transfer you have already. It is added, because the file doesn't show that they are the same. If they are, clear its tick, and the two become one entry."
        : `${counted(count, "new entry", "new entries")} may be the other side of a transfer you have already. They are added, because the file doesn't show that they are the same. Clear the tick of any that is, and the two become one entry.`;
}

/** What it means that some of them do more than the entry they look like. */
export function partOffer(count: number): string {
    return count === 1
        ? "One new entry has a line like one of yours. It is added, because it does more than yours does. If they are the same transaction, clear its tick. What that does to yours is said below it."
        : `${counted(count, "new entry", "new entries")} have a line like one of yours. They are added, because they do more than yours do. Clear the tick of any that is the same transaction. What that does to yours is said below each.`;
}

const ALIKE: Readonly<Record<Exclude<SimilarEntry["same"][number], "transfer">, string>> = Object.freeze({
    payee: "payee",
    date: "date",
    amount: "amount",
});

/** What the two have in common: `Same date and amount`. */
export function alikeWords(same: SimilarEntry["same"]): string {
    if (isTransfer({same})) return "Perhaps the two sides of one transfer";
    const parts = same.filter((part) => part !== "transfer").map((part) => ALIKE[part]);
    return `Same ${parts.length < 2 ? parts.join("") : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`}`;
}

/** What becomes of the user's entry, under a pair: `added` when the new one is ticked. */
export function answerWords({ifSame}: Pick<SimilarEntry, "ifSame">, added: boolean): string {
    if (ifSame === "") return "";
    return added ? `Ticked, it is added and yours stays as it is. Cleared: ${ifSame}` : ifSame;
}

/** After the import. */
export function sameResult(count: number): string | null {
    if (count === 0) return null;
    return count === 1
        ? "1 entry wasn't added, because you had it already. Yours now has the file's id."
        : `${counted(count, "entry", "entries")} weren't added, because you had them already. Yours now have the file's ids.`;
}

/** After an import that joined transfers the user said are the same. */
export function joinedResult(count: number): string | null {
    if (count === 0) return null;
    return count === 1 ? "1 transfer was joined with its other side." : `${counted(count, "transfer")} were joined with their other sides.`;
}
