// The whole-book import screen's decisions: what each name in the file is
// going to be, what is worth asking about, and what the import will say about
// all of it. Pure functions over the preview and the answers so far, so each is
// tested by naming its inputs.
//
// The engine works out a suggestion for every name and says which ones need a
// person (`BookSource.group`). An answer is held here until Import is pressed.

import type {QbMapping} from "#lib/api/native.js";
import {validateName} from "#ui/accounts/model.js";
import type {BookBalance, BookSource, QbIdMatches, QbKeepPlan, QbReconciled, SourceKind} from "./importTypes";

/** What the user said a name is. A kind alone asks for another suggestion. */
export interface Answer {
    readonly account?: string;
    readonly kind?: SourceKind;
}

export type Answers = Readonly<Record<string, Answer>>;

// ---------------------------------------------------------------------------
// Kinds, in plain words
// ---------------------------------------------------------------------------

interface KindWords {
    readonly label: string;
    /** One sentence: what picking it means. */
    readonly meaning: string;
}

/** Every kind as the screen says it. No accounting terms: the reader may never have met one. */
export const KIND_WORDS: Readonly<Record<SourceKind, KindWords>> = Object.freeze({
    expense: {label: "Spending", meaning: "What you paid for, such as food or rent."},
    income: {label: "Income", meaning: "Money you were paid, such as wages or interest."},
    transfers: {label: "Money moving between my accounts", meaning: "It leaves one of your accounts and arrives in another, so it isn't spending."},
    "no-category": {label: "No category yet", meaning: "Set aside as uncategorized, so you can sort it later in Review."},
    adjustment: {label: "Correction to match the bank", meaning: "An amount entered only to make a balance come out right."},
    "opening-balance": {label: "What I started with", meaning: "What an account held before its first entry."},
    tracked: {
        label: "An account I closed or left out",
        meaning: "It held your money, and the file has no list of its own for it. If you owed money on it, pick Loan or debt.",
    },
    bank: {label: "Bank account", meaning: "A checking or savings account."},
    cash: {label: "Cash", meaning: "Money in your wallet or a cash box."},
    "credit-card": {label: "Credit card", meaning: "A card you pay off later."},
    investment: {label: "Investments", meaning: "A brokerage or retirement account."},
    "other-asset": {label: "Something I own", meaning: "A house, a car, or money someone owes you."},
    "other-liability": {label: "Loan or debt", meaning: "A mortgage, a loan, or anything else you owe."},
    equity: {label: "Neither spending nor income", meaning: "Kept out of both, such as money you put into a business."},
});

const CATEGORY_FIRST: readonly SourceKind[] = [
    "expense",
    "income",
    "transfers",
    "no-category",
    "adjustment",
    "opening-balance",
    "tracked",
    "other-liability",
    "bank",
    "credit-card",
    "cash",
    "investment",
    "other-asset",
];
const ACCOUNT_FIRST: readonly SourceKind[] = [
    "bank",
    "credit-card",
    "cash",
    "investment",
    "other-asset",
    "other-liability",
    "tracked",
    "transfers",
    "opening-balance",
    "adjustment",
    "expense",
    "income",
    "no-category",
];

/** The kinds to pick from for a name, the likely ones first. */
export function kindChoices(source: Pick<BookSource, "role" | "kind">): readonly SourceKind[] {
    const order = source.role === "account" || source.role === "transfer-target" ? ACCOUNT_FIRST : CATEGORY_FIRST;
    return source.kind === "equity" ? [...order, "equity"] : order;
}

/** What an account's own name says it is, for a source that says nothing (QuickBooks). */
function kindOfAccount(account: string | null): SourceKind | null {
    const top = account?.split(":")[0].toLowerCase() ?? "";
    if (top.startsWith("expense")) return "expense";
    if (top.startsWith("income") || top.startsWith("revenue")) return "income";
    if (top.startsWith("asset")) return "other-asset";
    if (top.startsWith("liabilit")) return "other-liability";
    return top.startsWith("equity") ? "equity" : null;
}

/** Which of the kinds an account named so can be. */
const KINDS_UNDER: Readonly<Partial<Record<SourceKind, readonly SourceKind[]>>> = {
    expense: ["expense", "no-category"],
    income: ["income", "no-category"],
    "other-asset": ["other-asset", "bank", "cash", "investment", "tracked"],
    "other-liability": ["other-liability", "credit-card", "tracked"],
    equity: ["equity", "opening-balance", "adjustment", "transfers"],
};

/** What a name is once its account was typed: what it was, unless the account says otherwise. */
function kindAfter(account: string, was: SourceKind | null): SourceKind | null {
    const now = kindOfAccount(account);
    if (now === null) return was;
    return was !== null && KINDS_UNDER[now]?.includes(was) === true ? was : now;
}

/**
 * The answers once `names` are given `answer`. A picked kind asks for an
 * account again. A typed account can say that the name isn't the kind it was
 * taken for (`expenses:fees` for what looked like a transfer), and then the
 * kind is said with it: the engine declares the account by its kind.
 */
export function answeredWith(answers: Answers, sources: readonly BookSource[], names: readonly string[], answer: Answer): Answers {
    const {account} = answer;
    if (answer.kind !== undefined || account === undefined) return {...answers, ...Object.fromEntries(names.map((name) => [name, answer]))};
    const kinds = new Map(sources.map(({name, kind}) => [name, kind]));
    const given = names.map((name): readonly [string, Answer] => {
        const picked = answers[name]?.kind;
        const was = picked ?? kinds.get(name) ?? null;
        const now = kindAfter(account, was);
        const said = now !== null && was !== null && (picked !== undefined || now !== was);
        return [name, said ? {account, kind: now} : {account}];
    });
    return {...answers, ...Object.fromEntries(given)};
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

export type MapSection = "accounts" | "check" | "sure";

/** One name, with where it goes. */
export interface MapRow {
    readonly source: BookSource;
    readonly section: MapSection;
    readonly kind: SourceKind | null;
    /** Where it goes, or null while nothing says. */
    readonly account: string | null;
    /** The engine has yet to say where a name of the newly picked kind goes. */
    readonly pending: boolean;
    /** The user settled it, or the journal did before. */
    readonly settled: boolean;
    /** The other names that go to the same account. */
    readonly sharedWith: readonly string[];
}

/**
 * Every name as a row. `asked` holds the names that have needed a look since
 * the file was opened: an answered one stays where it was, ticked, so nothing
 * moves under the cursor. `reopened` holds the ones whose answer was taken
 * back since `sources` was read, which still has it.
 */
export function mapRows(
    sources: readonly BookSource[],
    answers: Answers,
    asked: ReadonlySet<string>,
    reopened: ReadonlySet<string> = new Set()
): readonly MapRow[] {
    const rows = sources.map((source) => {
        const answer = answers[source.name];
        const undone = answer === undefined && reopened.has(source.name);
        const pending = undone || (answer?.kind !== undefined && answer.account === undefined && answer.kind !== source.kind);
        const account = answer?.account ?? (pending ? null : source.account);
        return {
            source,
            section: asked.has(source.name) || source.group === "check" ? ("check" as const) : source.group,
            kind: answer?.kind ?? (answer?.account === undefined ? (source.kind ?? kindOfAccount(account)) : kindAfter(answer.account, source.kind)),
            account,
            pending,
            settled: answer !== undefined || (source.answeredBy !== null && !undone),
        };
    });
    const names = new Map<string, string[]>();
    for (const {account, source} of rows) {
        if (account === null) continue;
        const at = names.get(account);
        if (at === undefined) names.set(account, [source.name]);
        else at.push(source.name);
    }
    return rows.map((row) => {
        const together = row.account === null ? [] : (names.get(row.account) ?? []);
        return {...row, sharedWith: together.length < 2 ? [] : together.filter((name) => name !== row.source.name)};
    });
}

/** The names still waiting for a look. */
export function openChecks(rows: readonly MapRow[]): readonly MapRow[] {
    return rows.filter((row) => row.section === "check" && !row.settled);
}

/** The names nothing gives an account: an import can't be made with one. */
export function withoutAccount(rows: readonly MapRow[]): readonly MapRow[] {
    return rows.filter((row) => row.account === null && !row.pending);
}

/** Rows whose name, account or kind has `find` in it. */
export function findRows(rows: readonly MapRow[], find: string): readonly MapRow[] {
    const wanted = find.trim().toLowerCase();
    if (wanted === "") return rows;
    return rows.filter((row) => {
        const kind = row.kind === null ? "" : KIND_WORDS[row.kind].label;
        return [row.source.name, row.account ?? "", kind].some((text) => text.toLowerCase().includes(wanted));
    });
}

/** How a name reads under the row above it: `Fuel`, one step in, below `Auto`. */
export interface NameInTree {
    readonly label: string;
    readonly depth: number;
}

/** Each of `rows`' names, short where the name above it already says the start. */
export function namesInTree(rows: readonly MapRow[]): readonly NameInTree[] {
    const above: string[] = [];
    return rows.map(({source: {name}}) => {
        while (above.length > 0 && !name.startsWith(`${above[above.length - 1]}:`)) above.pop();
        const parent = above[above.length - 1];
        const depth = above.length;
        above.push(name);
        return {label: parent === undefined ? name : name.slice(parent.length + 1), depth};
    });
}

// ---------------------------------------------------------------------------
// Words for a row
// ---------------------------------------------------------------------------

/** A plain number with its thousands apart: `-105709.25` as `-105,709.25`. */
export function groupDigits(amount: string): string {
    const [whole, cents] = amount.split(".");
    const grouped = whole.replace(/\B(?=(\d{3})+$)/g, ",");
    return cents === undefined ? grouped : `${grouped}.${cents}`;
}

/** Two amounts written out, compared without their currency and commas. */
export function sameAmount(a: string, b: string): boolean {
    const bare = (text: string): string => `${text.includes("-") ? "-" : ""}${text.replace(/\D/g, "")}`;
    return bare(a) === bare(b);
}

/** An amount's minus sign, before its currency (`-$40.00`) or after it (`$-40.00`). */
const MINUS = /-(?=\D{0,4}\d)/;

function unsigned(amount: string): string {
    return groupDigits(amount.replace(MINUS, ""));
}

function isZero(amount: string): boolean {
    return !/[1-9]/.test(amount);
}

/** What a name's entries come to, said the way its kind is thought of: a debt is owed, income is earned. */
export function totalWords(row: Pick<MapRow, "kind"> & {readonly source: Pick<BookSource, "total">}): string {
    const {total} = row.source;
    if (total === null) return "";
    const negative = MINUS.test(total) && !isZero(total);
    switch (row.kind) {
        case "credit-card":
        case "other-liability":
            return isZero(total) ? "nothing owed" : negative ? `you owe ${unsigned(total)}` : `${unsigned(total)} in credit`;
        case "income":
            return negative || isZero(total) ? unsigned(total) : `-${unsigned(total)}`;
        case "transfers":
        case "adjustment":
        case "opening-balance":
        case "equity":
            return `adds up to ${groupDigits(isZero(total) ? "0" : total)}`;
        default:
            return groupDigits(total);
    }
}

/** An account's balance after the import, in the words its name's row used. */
export function balanceWords({names, balance}: Pick<BookBalance, "names" | "balance">, rows: readonly MapRow[]): string {
    const kind = rows.find((row) => names.includes(row.source.name))?.kind;
    return kind === undefined ? groupDigits(balance) : totalWords({kind, source: {total: balance}});
}

export function counted(count: number, one: string, many = `${one}s`): string {
    return `${groupDigits(String(count))} ${count === 1 ? one : many}`;
}

/** `2015 to 2025`, or the one year. */
export function yearsWords(first: string, last: string): string {
    const [from, to] = [first.slice(0, 4), last.slice(0, 4)];
    return from === to ? from : `${from} to ${to}`;
}

const STATEMENT_QUESTION = " Does that match your last statement?";

/** Whether there is a reconciled total to compare with a paper statement. */
export function asksToCompare({through, balance}: Pick<QbReconciled, "through" | "balance">): boolean {
    return through !== null && balance !== null;
}

/** What the engine says about an account's reconciled entries, on that account's own row: without its name, and without the question once it is answered. */
export function reconciledWords({message, sources}: Pick<QbReconciled, "message" | "sources">, answered: boolean): string {
    const name = `${sources.join(" and ")}: `;
    const said = message.startsWith(name) ? message.slice(name.length) : message;
    const left = answered ? said.replace(STATEMENT_QUESTION, "") : said;
    return withDigitsGrouped(left.charAt(0).toUpperCase() + left.slice(1));
}

/** The same on the result page, where the question has been asked already: with the account's name, as nothing else there says it. */
export function reconciledResult(message: string): string {
    return withDigitsGrouped(message.replace(STATEMENT_QUESTION, ""));
}

/** The figures in a sentence of the engine's as the rows write them: `balance 128,909.25`. */
export function withDigitsGrouped(text: string): string {
    return text.replace(/\d{4,}\.\d+/g, groupDigits);
}

/** What is wrong with a typed account name, or null. The engine has the last word when the import is made. */
export function accountProblem(account: string): string | null {
    const text = account.trim();
    if (text === "") return "Type an account name.";
    return validateName(text);
}

/** The app a file came from, in the middle of a sentence. A QIF file doesn't say which one wrote it. */
export function appWords(source: string, label: string): string {
    return source === "qif" ? "the app it came from" : label;
}

// ---------------------------------------------------------------------------
// The page's own words
// ---------------------------------------------------------------------------

/** What a file holds, in a line: `1,509 entries from 2015 to 2025, in 3 accounts and 152 categories.` */
export function bookSummary(transactions: number, sources: readonly BookSource[]): string {
    const entries = counted(transactions, "transaction");
    const dated = sources.filter((source) => source.firstDate !== "");
    if (dated.length === 0) return `${entries}.`;
    const first = dated.reduce((low, {firstDate}) => (firstDate < low ? firstDate : low), dated[0].firstDate);
    const last = dated.reduce((high, {lastDate}) => (lastDate > high ? lastDate : high), dated[0].lastDate);
    const years = yearsWords(first, last);
    const when = years.includes(" ") ? `from ${years}` : `in ${years}`;
    const accounts = sources.filter((source) => source.role === "account").length;
    const categories = sources.filter((source) => source.role === "category").length;
    const holds = [accounts > 0 ? counted(accounts, "account") : null, categories > 0 ? counted(categories, "category", "categories") : null];
    const said = holds.filter((part) => part !== null).join(" and ");
    return `${entries} ${when}${said === "" ? "" : `, in ${said}`}.`;
}

/** How many of a file's transactions the journal has from an earlier import, and what is left for this one. Null for a first import. */
export function heldAlready(idMatches: QbIdMatches | null, same = 0): string | null {
    if (idMatches === null) return null;
    const held = idMatches.unchanged + idMatches.conflictingTotal;
    if (held === 0) return null;
    if (idMatches.new === 0) return "Every one that can be read is in your journal already, so there is nothing new to import.";
    return `${groupDigits(String(held))} ${held === 1 ? "is" : "are"} in your journal already, so ${counted(idMatches.new - same, "new one")} would be added.`;
}

/** Beside Import: what is still open, and what pressing it does about that. */
export function importNote({
    open,
    problems,
    missing,
    button = "Import",
}: {
    readonly open: number;
    readonly problems: number;
    readonly missing: number;
    /** What the button is called. */
    readonly button?: string;
}): string {
    if (missing > 0) return `${counted(missing, "name")} ${missing === 1 ? "needs" : "need"} an account first.`;
    const left = [
        open > 0 ? `${counted(open, "name")} to check, which ${open === 1 ? "goes" : "go"} in as shown` : null,
        problems > 0 ? `${counted(problems, "record")} that can't be read, which ${problems === 1 ? "is" : "are"} left out` : null,
    ].filter((part) => part !== null);
    return left.length === 0 ? `Nothing is written until you press ${button}.` : `Still ${left.join(", and ")}.`;
}

/** The names that become one account, or null: said before the import, because they can't be told apart afterwards. */
export function sharedNote(rows: readonly MapRow[]): string | null {
    const shared = rows.filter((row) => row.sharedWith.length > 0);
    const accounts = [...new Set(shared.map((row) => row.account))];
    if (accounts.length === 0) return null;
    return accounts.length === 1
        ? `${counted(shared.length, "name")} become one account, ${accounts[0]}.`
        : `${counted(shared.length, "name")} become ${accounts.length} accounts: ${accounts.slice(0, 3).join(", ")}${accounts.length > 3 ? ` and ${accounts.length - 3} more` : ""}.`;
}

/** The accounts the import adds: where the names go, less what the journal has. */
export function newAccounts(rows: readonly MapRow[], held: readonly string[]): readonly string[] {
    const known = new Set(held);
    return [...new Set(rows.flatMap((row) => (row.account === null || known.has(row.account) ? [] : [row.account])))].sort();
}

/** Whose balances to compare ours with, as a heading says it. */
export function compareWords(source: string, label: string): string {
    return source === "qif" ? "Quicken, or the app it came from" : label;
}

// ---------------------------------------------------------------------------
// What is sent
// ---------------------------------------------------------------------------

/** The answers so far for a preview. A name the file no longer has is left out: the engine refuses one. */
export function previewMapping(answers: Answers, known: ReadonlySet<string> | null): QbMapping {
    return Object.fromEntries(
        Object.entries(answers)
            .filter(([name]) => known === null || known.has(name))
            .map(([name, {account, kind}]) => [name, {...(account === undefined ? {} : {account}), ...(kind === undefined ? {} : {kind})}])
    );
}

/**
 * Where every name goes, for writing: the answers, and each suggestion the
 * screen shows, so what is written is what was shown. A name the journal has
 * settled already needs saying only when the user changed it.
 */
export function writtenMapping(sources: readonly BookSource[], answers: Answers): QbMapping {
    const mapping: QbMapping = {};
    for (const {name, account: suggested, answeredBy} of sources) {
        const answer = answers[name];
        if (answer === undefined && answeredBy !== null) continue;
        const account = answer?.account ?? suggested;
        if (account !== null) mapping[name] = {account, ...(answer?.kind === undefined ? {} : {kind: answer.kind})};
    }
    return mapping;
}

/** Keeping QuickBooks' names: each account to declare, with the type picked for it or suggested. */
export function keptMapping(plan: QbKeepPlan, picked: Readonly<Record<string, string>>): QbMapping {
    return Object.fromEntries(
        plan.accounts.flatMap(({source, name, type}) => {
            const letter = picked[source] ?? type;
            return letter === null ? [] : [[source, {account: name, type: letter}] as const];
        })
    );
}
