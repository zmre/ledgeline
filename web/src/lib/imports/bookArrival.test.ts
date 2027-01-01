import {describe, expect, it} from "vitest";
import {
    arrivalHeadline,
    arrivalRows,
    earlierNote,
    leftOutWords,
    missingWords,
    newlyMissing,
    oddPlace,
    offBalances,
    sameBalanceWords,
    unsureBalances,
    unusedByRules,
    unusedHeadline,
    withMatched,
} from "./bookArrival";
import type {Arrival, ArrivalSum, ArrivalTally} from "./importTypes";

const tally = (inFile: number, over: Partial<ArrivalTally> = {}): ArrivalTally => ({
    inFile,
    inBooks: inFile,
    joined: 0,
    matched: 0,
    skipped: 0,
    missing: 0,
    ...over,
});
const arrival = (over: Partial<Arrival> = {}): Arrival => ({
    transactions: tally(12),
    notes: tally(5),
    checkNumbers: tally(0),
    classes: tally(0),
    missing: [],
    missingTotal: 0,
    missingEarlier: 0,
    leftOut: [],
    balances: [],
    ...over,
});
const sum = (over: Partial<ArrivalSum> = {}): ArrivalSum => ({
    names: ["Checking"],
    account: "assets:checking",
    inFile: "$1800.00",
    inBooks: "$1800.00",
    difference: null,
    isKnown: true,
    records: [],
    recordsTotal: 0,
    fromStart: true,
    message: "",
    ...over,
});

describe("UNIT bookArrival", () => {
    it("lists only what the file has, and says where the rest went", () => {
        const rows = arrivalRows(arrival({transactions: tally(12, {inBooks: 9, joined: 2, skipped: 1})}));
        expect(rows.map((row) => row.label)).toEqual(["Transactions", "Notes"]);
        expect(rows[0].rest).toEqual(["2 joined with the other half of a transfer", "1 in records left out"]);
    });

    it("counts what was left out for an entry of the user's own as that, not as arrived", () => {
        const some = arrival({transactions: tally(12, {inBooks: 8, matched: 3, skipped: 1})});
        expect(arrivalRows(some)[0].rest).toEqual(["3 left out, matched to yours", "1 in records left out"]);
        expect(arrivalHeadline(some, true)).toBe("Everything arrived, apart from 3 matched to yours and 1 record that can't be read");
        expect(arrivalHeadline(arrival({transactions: tally(12, {matched: 1})}), false)).toBe(
            "Everything in the file will arrive, apart from 1 matched to yours"
        );
        // One of the three is ticked, to be added after all.
        expect(withMatched(some, 2).transactions).toMatchObject({inBooks: 9, matched: 2});
        expect(withMatched(some, 3)).toEqual(some);
    });

    it("never says that everything arrived when an account has another balance", () => {
        const off = sum({difference: "$-200.00", isKnown: false});
        const one = arrival({balances: [sum(), off]});
        expect(offBalances(one)).toEqual([off]);
        expect(arrivalHeadline(one, false)).toBe("1 account won't have the balance it has in the app the file is from");
        expect(arrivalHeadline(one, true)).toBe("1 account doesn't have the balance it has in the app the file is from");
        expect(arrivalHeadline(arrival({balances: [off, {...off, isKnown: true}]}), true)).toBe(
            "2 accounts don't have the balance they have in the app the file is from"
        );
        // The user has said that others are the same since these were compared.
        expect(withMatched(one, 0, true).balances).toBeNull();
        expect(offBalances({balances: null})).toEqual([]);
    });

    it("says that an account has something to look at when its balance is the same", () => {
        const fee = {line: 7, date: "1/6'26", payee: "", amount: "$-25.00", why: "unsure"} as const;
        const one = sum({isKnown: false, records: [fee], recordsTotal: 1, message: "1 of its records has a minus."});
        const some = arrival({balances: [sum(), one]});
        expect([offBalances(some), unsureBalances(some)]).toEqual([[], [one]]);
        expect(arrivalHeadline(some, true)).toBe("Everything arrived, but 1 account has entries to check");
        expect(sameBalanceWords(one, "Quicken")).toBeNull();
    });

    it("says that a balance is the one the app has only when the file has its start", () => {
        expect(sameBalanceWords(sum(), "Quicken")).toBe("Its balance is the same as in Quicken: $1,800.00.");
        expect(sameBalanceWords(sum({fromStart: false}), "Quicken")).toBe("The file has the same for these days: $1,800.00.");
        expect(sameBalanceWords(sum({difference: "$1.00"}), "Quicken")).toBeNull();
        // The rest adds up, but one of its amounts can't be read.
        expect(sameBalanceWords(sum({message: "The amount of 1 more record can't be read, so its balance can be another one."}), "Quicken")).toBeNull();
        // Beside what is reconciled, which is another figure.
        expect(sameBalanceWords(sum(), "Quicken", true)).toBe("Counting everything, reconciled or not, its balance is the same as in Quicken: $1,800.00.");
        expect(sameBalanceWords(sum({fromStart: false}), "Quicken", true)).toBe(
            "Counting everything, reconciled or not, the file has the same for these days: $1,800.00."
        );
        // The rest adds up, but one of its amounts can't be read.
        expect(sameBalanceWords(sum({message: "The amount of 1 more record can't be read, so its balance can be another one."}), "Quicken")).toBeNull();
        const odd = {line: 42, date: "1/5'25", payee: "Transfer", amount: "$-200.00", why: "twice"} as const;
        expect([oddPlace(odd), oddPlace({...odd, line: null})]).toEqual(["Line 42", "Yours"]);
    });

    it("says it in one sentence, before and after", () => {
        expect(arrivalHeadline(arrival(), false)).toBe("Everything in the file will arrive");
        expect(arrivalHeadline(arrival(), true)).toBe("Everything arrived");
        expect(arrivalHeadline(arrival({transactions: tally(12, {skipped: 1})}), true)).toBe("Everything arrived, apart from 1 record that can't be read");
        expect(arrivalHeadline(arrival({missingTotal: 3, missingEarlier: 1}), true)).toBe("2 things didn't arrive");
        expect(arrivalHeadline(arrival({missingTotal: 1}), false)).toBe("1 thing in the file won't arrive");
    });

    it("doesn't blame this import for what an earlier one lacks", () => {
        const earlier = arrival({missingTotal: 4, missingEarlier: 4});
        expect(newlyMissing(earlier)).toBe(0);
        expect(arrivalHeadline(earlier, true)).toBe("Everything arrived");
        expect(earlierNote(earlier)).toBe("4 details in the file aren't in entries you imported before. Those entries stay as they are.");
        expect(earlierNote(arrival())).toBeNull();
    });

    it("names what is missing, and why a line isn't used", () => {
        expect(missingWords({part: "note", text: "paid in cash"})).toBe("Note: paid in cash");
        expect(missingWords({part: "transaction", text: ""})).toBe("The whole transaction");
        const left = (reason: string): string => leftOutWords({section: "Bank", code: "X", lines: [3, 4], reason});
        expect(left("address")).toBe("2 lines of payees' addresses");
        expect(left("section")).toContain("holds no transactions");
        expect(left("no-place")).toContain("a journal has no place for");
        expect(left("share-split")).toBe("2 lines of a share split. The number of shares isn't changed, so correct it yourself");
        expect(left("unknown")).toContain("isn't part of the format");
    });

    it("says which of a statement's details its rules file leaves out", () => {
        const some = arrival({checkNumbers: tally(40, {missing: 38}), notes: tally(12, {missing: 12})});
        expect(unusedByRules(some)).toEqual(["38 of 40 check numbers", "12 memos"]);
        expect(unusedHeadline(some, false)).toBe("The rules file doesn't use 38 of 40 check numbers or 12 memos. They won't be in your journal.");
        expect(unusedHeadline(some, true)).toBe("The rules file doesn't use 38 of 40 check numbers or 12 memos, so your journal doesn't have them.");
        expect(unusedHeadline(arrival(), true)).toBeNull();
    });
});
