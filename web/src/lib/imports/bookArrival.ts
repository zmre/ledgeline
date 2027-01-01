// Did everything in the file arrive? The engine counts the file's own lines
// and looks for each thing in the journal (`Arrival`); this says what it found.

import {counted, groupDigits} from "./bookMapping";
import type {Arrival, ArrivalMissing, ArrivalPart, ArrivalSum, ArrivalTally} from "./importTypes";

/** One line of the table: what the file has, how many are in the journal, and where the rest went. */
export interface ArrivalRow {
    readonly part: ArrivalPart;
    readonly label: string;
    readonly inFile: number;
    readonly inBooks: number;
    /** What accounts for the others. */
    readonly rest: readonly string[];
    readonly missing: number;
}

export function arrivalRows(arrival: Arrival): readonly ArrivalRow[] {
    const row = (part: ArrivalPart, label: string, tally: ArrivalTally): ArrivalRow => ({
        part,
        label,
        inFile: tally.inFile,
        inBooks: tally.inBooks,
        rest: [
            tally.joined > 0 ? `${counted(tally.joined, "joined", "joined")} with the other half of a transfer` : null,
            tally.matched > 0 ? `${groupDigits(String(tally.matched))} left out, matched to yours` : null,
            tally.skipped > 0 ? `${tally.skipped} in records left out` : null,
        ].filter((part) => part !== null),
        missing: tally.missing,
    });
    return [
        row("transaction", "Transactions", arrival.transactions),
        row("note", "Notes", arrival.notes),
        row("check-number", "Check numbers", arrival.checkNumbers),
        row("class", "Classes and tags", arrival.classes),
    ].filter(({part, inFile}) => part === "transaction" || inFile > 0);
}

/**
 * `arrival`, when `matched` of the entries that look like the user's own are left
 * out and the rest are added. `isChanged`: those aren't the ones that the balances
 * were compared with.
 */
export function withMatched({balances, ...rest}: Arrival, matched: number, isChanged = false): Arrival {
    const arrival = {...rest, balances: isChanged ? null : balances};
    const {transactions} = arrival;
    if (transactions.matched === matched) return arrival;
    return {...arrival, transactions: {...transactions, matched, inBooks: transactions.inBooks + transactions.matched - matched}};
}

/** Missing from what this import writes, rather than from entries the journal had already. */
export function newlyMissing(arrival: Arrival): number {
    return arrival.missingTotal - arrival.missingEarlier;
}

/** The accounts that don't come to what the file has for them. */
export function offBalances({balances}: Pick<Arrival, "balances">): readonly ArrivalSum[] {
    return (balances ?? []).filter(({difference}) => difference !== null);
}

/**
 * Those that do, but have something to look at: a record whose sign can mean two things,
 * or transfers that are there twice and cancel out.
 */
export function unsureBalances({balances}: Pick<Arrival, "balances">): readonly ArrivalSum[] {
    return (balances ?? []).filter(({difference, records}) => difference === null && records.length > 0);
}

/** One of its records, or of the user's entries: `Line 42` or `Yours`. */
export const oddPlace = ({line}: ArrivalSum["records"][number]): string => (line === null ? "Yours" : `Line ${line}`);

/**
 * That an account comes to what it does in `app`: null when it doesn't, or has something to look at, which `message` says.
 * `besideReconciled` when what is reconciled in it is on the page too, which is another figure.
 */
export function sameBalanceWords({difference, fromStart, inFile, records}: ArrivalSum, app: string, besideReconciled = false): string | null {
    if (difference !== null || records.length > 0) return null;
    const said = fromStart ? `its balance is the same as in ${app}: ${groupDigits(inFile)}.` : `the file has the same for these days: ${groupDigits(inFile)}.`;
    return besideReconciled ? `Counting everything, reconciled or not, ${said}` : `${said.charAt(0).toUpperCase()}${said.slice(1)}`;
}

/** The one sentence to read. `saved` is after the import. */
export function arrivalHeadline(arrival: Arrival, saved: boolean): string {
    const missing = newlyMissing(arrival);
    if (missing > 0) return saved ? `${counted(missing, "thing")} didn't arrive` : `${counted(missing, "thing")} in the file won't arrive`;
    const off = offBalances(arrival).length;
    if (off > 0) {
        const verb = saved ? (off === 1 ? "doesn't" : "don't") : "won't";
        return `${counted(off, "account")} ${verb} have the balance ${off === 1 ? "it has" : "they have"} in the app the file is from`;
    }
    const unsure = unsureBalances(arrival).length;
    if (unsure > 0) {
        const but = `but ${counted(unsure, "account")} ${unsure === 1 ? "has" : "have"} entries to check`;
        return saved ? `Everything arrived, ${but}` : `Everything in the file will arrive, ${but}`;
    }
    const {matched, skipped} = arrival.transactions;
    const apart = [
        matched > 0 ? `${groupDigits(String(matched))} matched to yours` : null,
        skipped > 0 ? `${counted(skipped, "record")} that can't be read` : null,
    ].filter((part) => part !== null);
    const but = apart.length > 0 ? `, apart from ${apart.join(" and ")}` : "";
    return saved ? `Everything arrived${but}` : `Everything in the file will arrive${but}`;
}

/**
 * Entries imported before now lack something the file has. The import leaves
 * them as they are, unless it fills them in: `offered` says that it could.
 */
export function earlierNote(arrival: Arrival, offered = false): string | null {
    const count = arrival.missingEarlier;
    if (count === 0) return null;
    const then = offered ? `"Fill in missing details" can add what has a place.` : "Those entries stay as they are.";
    return `${counted(count, "detail")} in the file ${count === 1 ? "isn't" : "aren't"} in entries you imported before. ${then}`;
}

const PART_WORDS: Readonly<Record<ArrivalPart, string>> = Object.freeze({
    transaction: "The whole transaction",
    note: "Note",
    "check-number": "Check number",
    class: "Class or tag",
    line: "Line",
});

/** The import is in the journal, and looking for it there failed: `why`. */
export function arrivalFailedWords(why: string): string {
    return `The import was written, but it couldn't be checked against the file afterwards: ${why}`;
}

/** What is missing: `Note: lunch with the choir`. */
export function missingWords({part, text}: Pick<ArrivalMissing, "part" | "text">): string {
    return text === "" ? PART_WORDS[part] : `${PART_WORDS[part]}: ${text}`;
}

/** Why some lines aren't used: `4 lines of payees' addresses`. */
export function leftOutWords({section, code, lines, reason}: Arrival["leftOut"][number]): string {
    const count = counted(lines.length, "line");
    switch (reason) {
        case "address":
            return `${count} of payees' addresses`;
        case "section":
            return `${count} of ${section}, which holds no transactions`;
        case "no-place":
            return `${count} beginning with ${code} in ${section}, which a journal has no place for`;
        case "share-split":
            return `${count} of a share split. The number of shares isn't changed, so correct it yourself`;
        default:
            return `${count} beginning with ${code} in ${section}, which isn't part of the format`;
    }
}

/** A bank file's check numbers or memos the rules file doesn't use: `38 of 40 check numbers`. */
export function unusedByRules(arrival: Arrival): readonly string[] {
    const said = (tally: ArrivalTally, one: string, many: string): string | null =>
        tally.missing === 0 ? null : `${tally.missing === tally.inFile ? "" : `${tally.missing} of `}${counted(tally.inFile, one, many)}`;
    return [said(arrival.checkNumbers, "check number", "check numbers"), said(arrival.notes, "memo", "memos")].filter((part) => part !== null);
}

/** What a bank file's own lines say about the rules file: `The rules file doesn't use 2 check numbers.` Null when nothing is left out. */
export function unusedHeadline(arrival: Arrival, saved: boolean): string | null {
    const unused = unusedByRules(arrival);
    if (unused.length === 0) return null;
    const one = arrival.checkNumbers.missing + arrival.notes.missing === 1;
    const what = `The rules file doesn't use ${unused.join(" or ")}`;
    return saved ? `${what}, so your journal doesn't have ${one ? "it" : "them"}.` : `${what}. ${one ? "It" : "They"} won't be in your journal.`;
}
