// Which `~` rule a new budget goal joins — the one question both Add paths on
// the Budget tab have to answer identically.
//
// There are two ways to add a goal. The per-period "+ Add monthly goal" button
// knows the rule it is adding to. The top-level "Add a budget goal" button
// cannot, because the period is not chosen until the modal is already open — so
// it used to send `addRule` carrying a name it made up (`"monthly budget"`), and
// a journal whose monthly rule was called anything else grew a second rule per
// goal:
//
//     ~ monthly  monthly budget
//         (expenses:whatever)    $5
//
//     ~ monthly  monthly budget
//         (expenses:other)    $10
//
// The engine joins on period AND name — `--budget=DESCPAT` filters on the name,
// so folding a goal into a differently-named rule would quietly change which
// filtered report it turns up in (`PeriodicDoc::joinable_block`). That is the
// right rule, and it means the remaining half of the fix has to be here: name
// the rule the goal is joining instead of guessing what it is called.
//
// So both paths ask this module, and a new rule is opened only when no rule
// states that period at all.

import {encodeDec} from "#lib/api/editMapping.js";
import type {BudgetChange} from "#lib/api/native.js";
import {
    isBudgetPeriod,
    type BudgetFile,
    type BudgetListing,
    type BudgetPeriod,
    type BudgetRule,
    type GoalDraft,
    type GoalSubmission,
} from "#lib/budget/types.js";

/**
 * The rule a new goal of `period` joins, and the file it is written in — as the
 * ENGINE decided it (`BudgetListing.joinable`, plan 26 B6): the first writable,
 * unlocked rule of that period, in file order.
 *
 * `null` means no rule states that period yet, and one has to be opened.
 *
 * This only finds the rule the engine named in the listing it sent, so the rule
 * the tab says it will add to is the rule that is actually added to — the same
 * rule `PeriodicDoc::joinable_block` would pick, with the locked-rule skip
 * decided in one place.
 */
export function joinableRule(listing: BudgetListing, period: string): {file: BudgetFile; rule: BudgetRule} | null {
    const target = isBudgetPeriod(period) ? listing.joinable[period] : undefined;
    if (target === undefined) return null;
    const file = listing.files.find((candidate) => candidate.journalId === target.journalId);
    const rule = file?.rules.find((candidate) => candidate.block === target.block);
    return file === undefined || rule === undefined ? null : {file, rule};
}

/**
 * The one change a confirmed goal modal asks for, and the file to send it to.
 *
 * Four shapes, in the order they are decided:
 *
 * - an existing goal whose period changed is a `move` (plan 54): the engine
 *   takes it out of its rule and into the same-named rule of the new period,
 *   in one write;
 * - any other existing goal is a `set` of its amount, in the file it already
 *   lives in;
 * - a new goal joins a rule — the one its modal was opened from when that rule
 *   still states the period the user settled on, else the first joinable rule of
 *   that period, wherever it lives;
 * - and only a period with no rule at all gets `addRule`.
 *
 * Why the period and not the rule the modal was opened from: the period is a
 * live field in the modal for an add (and for an edit of a goal that
 * {@link canChangePeriod}), so a goal opened from the monthly group and then submitted as
 * yearly has to land in a yearly rule. Deciding from the rule it was opened from
 * would file it under monthly, which is not what the form says.
 */
export function goalChange(listing: BudgetListing | null, draft: GoalDraft, submission: GoalSubmission): {journalId: string; change: BudgetChange} {
    const value = encodeDec(submission.value);
    if (draft.goal !== null) {
        const index = draft.goal.index;
        if (periodChanged(draft, submission.period)) {
            return {journalId: draft.journalId, change: {kind: "move", index, period: submission.period, value}};
        }
        return {journalId: draft.journalId, change: {kind: "set", index, value}};
    }
    const target = joinTarget(listing, draft, submission.period);
    if (target !== null) {
        return {journalId: target.journalId, change: {kind: "add", block: target.rule.block, account: submission.account, value}};
    }
    return {
        journalId: draft.journalId,
        change: {kind: "addRule", period: submission.period, description: defaultRuleName(submission.period), account: submission.account, value},
    };
}

/**
 * Whether the rule this goal would join already states a goal for `account`.
 *
 * The engine refuses a second goal for one account in one rule — hledger adds
 * the two lines together, so it is not another goal but an unreadable way of
 * writing the first (`PeriodicError::DuplicateGoal`). This is the same question
 * asked one step earlier, so the modal can say so beside the field instead of
 * letting the user find out from a refused save.
 *
 * It resolves the rule exactly as {@link goalChange} does, so what is warned
 * about and what would be refused cannot come apart.
 */
export function alreadyBudgeted(listing: BudgetListing | null, draft: GoalDraft, period: BudgetPeriod, account: string): boolean {
    if (draft.goal !== null) {
        if (!periodChanged(draft, period)) return false;
        const rule = moveTarget(listing, draft, period);
        return rule !== null && rule.goals.some((existing) => existing.account === account);
    }
    const target = joinTarget(listing, draft, period);
    return target !== null && target.rule.goals.some((existing) => existing.account === account);
}

/**
 * Whether an existing goal's period may be changed in the modal (plan 54, D1).
 *
 * Only an unlocked `(account)` goal in an unlocked rule of a plain period. A
 * real posting is part of its rule's balance group, and moving it would shrink
 * the counter-leg it leaves behind; the engine refuses one too
 * (`PeriodicError::Unmovable`), so this only keeps the form from offering it.
 */
export function canChangePeriod(draft: GoalDraft): boolean {
    const {goal, rule} = draft;
    return goal !== null && rule !== null && goal.unbalanced && goal.locked === null && rule.locked === null && rule.period.simple !== null;
}

/** Whether submitting `period` for an existing goal is a move rather than a set. */
function periodChanged(draft: GoalDraft, period: BudgetPeriod): boolean {
    return canChangePeriod(draft) && draft.rule?.period.simple !== period;
}

/**
 * The rule a moved goal lands in, if one already exists: in the goal's own
 * file, of the new period, under the same description — what
 * `PeriodicDoc::joinable_block` picks. Null means the engine opens a new rule.
 */
function moveTarget(listing: BudgetListing | null, draft: GoalDraft, period: BudgetPeriod): BudgetRule | null {
    const name = collapse(draft.rule?.description ?? "");
    const file = listing?.files.find((candidate) => candidate.journalId === draft.journalId);
    return file?.rules.find((rule) => rule.locked === null && rule.period.simple === period && collapse(rule.description) === name) ?? null;
}

/** A rule description as the engine compares it: trimmed, whitespace runs collapsed. */
function collapse(description: string): string {
    return description.trim().split(/\s+/).join(" ");
}

/**
 * Where a confirmed goal modal writes, in words — shown in the modal so the user
 * always knows which file (and which rule) a save touches. Files are named by
 * their path relative to the main journal (`journalId`), never by bare name, so
 * two `budget.journal`s in different folders cannot be confused.
 *
 * Resolved exactly as {@link goalChange} resolves the change, so what the
 * modal says and what the save does cannot come apart.
 */
export function goalDestination(listing: BudgetListing | null, draft: GoalDraft, period: BudgetPeriod): string {
    const rule = (r: BudgetRule): string => (r.description.trim() === "" ? `the ~ ${r.period.raw} rule` : `“${r.description.trim()}”`);
    const opened = (journalId: string, name: string): string => `a new ~ ${period} rule “${name}” at the end of ${journalId}`;
    if (draft.goal !== null) {
        if (!periodChanged(draft, period)) {
            const named = draft.rule === null ? "" : ` · ${rule(draft.rule)}`;
            return `Saved in ${draft.journalId} · line ${draft.goal.line}${named}`;
        }
        const target = moveTarget(listing, draft, period);
        if (target !== null) return `Moves to ${rule(target)} in ${draft.journalId}`;
        return `Moves to ${opened(draft.journalId, collapse(draft.rule?.description ?? ""))}`;
    }
    const target = joinTarget(listing, draft, period);
    if (target !== null) return `Joins ${rule(target.rule)} in ${target.journalId}`;
    return `Starts ${opened(draft.journalId, defaultRuleName(period))}`;
}

/** The rule a new goal joins, preferring the one its modal was opened from. */
function joinTarget(listing: BudgetListing | null, draft: GoalDraft, period: BudgetPeriod): {journalId: string; rule: BudgetRule} | null {
    if (draft.rule !== null && draft.rule.period.simple === period) return {journalId: draft.journalId, rule: draft.rule};
    const found = listing === null ? null : joinableRule(listing, period);
    return found === null ? null : {journalId: found.file.journalId, rule: found.rule};
}

/**
 * The name a brand-new rule is created with.
 *
 * `--budget=DESCPAT` matches on it, so it is worth being a real name rather than
 * blank — and naming it after its period is what makes "one rule per interval"
 * legible in the file itself.
 *
 * It is only ever used for a period that has no rule yet. A goal joining an
 * existing rule takes that rule's name, whatever it happens to be, because the
 * rule is named by its `block` handle rather than described.
 */
export function defaultRuleName(period: BudgetPeriod): string {
    return `${period} budget`;
}
