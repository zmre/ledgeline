// "Probably the same": new entries of a file that look like ones the journal
// has from somewhere else, typed by hand or read from a bank. They aren't added
// unless the user says that one is another transaction.

import {counted} from "./bookMapping";
import type {SimilarEntry} from "./importTypes";

/** What it means, over the list. */
export function sameOffer(count: number): string {
    return count === 1
        ? "One new entry looks like one you have already, so it isn't added. Yours stays, and the next import will know it. If it is a different transaction, tick it to add it."
        : `${counted(count, "new entry", "new entries")} look like ones you have already, so they aren't added. Yours stay, and the next import will know them. Tick any that is a different transaction to add it.`;
}

const ALIKE: Readonly<Record<SimilarEntry["same"][number], string>> = Object.freeze({payee: "payee", date: "date", amount: "amount"});

/** What the two have in common: `Same date and amount`. */
export function alikeWords(same: SimilarEntry["same"]): string {
    const parts = same.map((part) => ALIKE[part]);
    return `Same ${parts.length < 2 ? parts.join("") : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`}`;
}

/** After the import. */
export function sameResult(count: number): string | null {
    if (count === 0) return null;
    return count === 1
        ? "1 entry wasn't added, because you had it already. Yours now has the file's id."
        : `${counted(count, "entry", "entries")} weren't added, because you had them already. Yours now have the file's ids.`;
}
