// The records of a whole-book export that can't be read: what each one is
// missing, what leaving it out does to an account, and the corrections made
// here. Pure, as `bookMapping.ts` is.

import {amountInputProblem, decToInput, parseAmountInput} from "#lib/api/editMapping.js";
import {counted, groupDigits} from "./bookMapping";
import type {BookFix, QbProblem} from "./importTypes";

/** What was decided about a record. */
export type ProblemState = "open" | "fixed" | "skipped";

export interface ProblemRow {
    readonly problem: QbProblem;
    readonly state: ProblemState;
    readonly fix: BookFix | null;
}

/** Whether `fix` says what `problem` asks for. A record can have a second fault, asked about once the first is corrected. */
function settles(fix: BookFix, problem: QbProblem): boolean {
    return problem.fix !== null && fix[problem.fix] !== undefined;
}

/**
 * Every record that couldn't be read since the file was opened, in file order.
 * One that was corrected here stays, ticked, unless the engine now asks for
 * something else in it. One the engine no longer lists
 * though nothing was corrected here was put right in the file, and goes.
 */
export function problemRows(
    seen: readonly QbProblem[],
    listed: readonly QbProblem[],
    fixes: ReadonlyMap<string, BookFix>,
    skipped: ReadonlySet<string>
): readonly ProblemRow[] {
    const live = new Set(listed.map((problem) => problem.id));
    return seen.flatMap((problem): ProblemRow[] => {
        const fix = fixes.get(problem.id) ?? null;
        if (fix !== null && (!live.has(problem.id) || settles(fix, problem))) return [{problem, state: "fixed", fix}];
        if (!live.has(problem.id)) return [];
        return [{problem, state: skipped.has(problem.id) ? "skipped" : "open", fix}];
    });
}

/** `seen` with the records of `listed` it doesn't have, or has with other words, in file order. */
export function withListed(seen: readonly QbProblem[], listed: readonly QbProblem[]): readonly QbProblem[] {
    const byId = new Map(seen.map((problem) => [problem.id, problem]));
    for (const problem of listed) byId.set(problem.id, problem);
    return [...byId.values()].sort((a, b) => a.line - b.line);
}

/** What an account's balance is like without the record. */
export function effectOfLeavingOut({account, amount, reconciled}: Pick<QbProblem, "account" | "amount" | "reconciled">, app: string): string {
    if (account === null) return "Without it, the import has one transaction fewer.";
    const less = amount !== null && !amount.startsWith("-");
    const change =
        amount === null
            ? `Without it, ${account}'s balance will be off by its amount.`
            : `Without it, ${account} will show ${groupDigits(amount.replace(/^-/, ""))} ${less ? "less" : "more"} than in ${app}.`;
    return reconciled ? `${change} It is marked reconciled there, so the reconciled total changes too.` : change;
}

/** The section's heading. */
export function problemsTitle(rows: readonly ProblemRow[], unlisted: number): string {
    const open = rows.filter((row) => row.state === "open").length + unlisted;
    if (open > 0) return `${counted(open, "record")} can't be read`;
    const left = rows.filter((row) => row.state === "skipped").length;
    return left > 0 ? `${counted(left, "record")} left out` : "Every record can be read now";
}

/**
 * A typed amount as a plain number, or why it isn't one. It reads what the
 * entry editor reads, `12,50` as well as `12.50`, and what people copy from a
 * statement: `$1,234.5`, `(12.00)`.
 */
export function readAmount(text: string): {readonly amount: string} | {readonly problem: string} {
    const bare = text.replace(/[\s$€£]/g, "").replace(/−/g, "-");
    const inside = /^\((.+)\)$/.exec(bare);
    const signed = inside === null ? bare : `-${inside[1]}`;
    const read = parseAmountInput(signed);
    if (read === null) return {problem: (/^-?[\d.,]+$/.test(signed) ? amountInputProblem(signed) : null) ?? "Type a number, such as -12.50."};
    return {amount: decToInput(read, ".")};
}

/** What a correction says: `Dated 2025-11-20`, `Amount -90.00`, or both. */
export function fixWords({date, amount}: BookFix): string {
    if (date === undefined) return `Amount ${groupDigits(amount ?? "")}`;
    return amount === undefined ? `Dated ${date}` : `Dated ${date}, amount ${groupDigits(amount)}`;
}

/** Why an import wasn't made. A refusal of the engine's says itself that nothing was written. */
export function notImportedWords(why: string): string {
    return `${/nothing was (imported|written)/i.test(why) ? "" : "Nothing was imported. "}${why} Your answers are still here.`;
}

/** The records as text, to keep or to mail: what is wrong with each, then its own lines. */
export function problemsAsText(problems: readonly QbProblem[]): string {
    return problems.map(({line, account, reason, text}) => `Line ${line}${account === null ? "" : `, ${account}`}: ${reason}\n${text}\n`).join("\n");
}
