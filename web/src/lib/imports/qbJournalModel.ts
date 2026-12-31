// The QuickBooks Online Journal import panel's decisions, all
// of them, as pure functions — same discipline `importModel.ts`/`aliasModel.ts`
// state at their own heads: no Svelte, no DOM, no `fetch`, so every judgement
// call is tested by naming its inputs and reading its answer.
//
// The contract is deliberately narrow: the ONLY client-side
// detection this screen may do is read `StagedFile.format` — no heuristics, no
// confidence UI, no confirmation step (`POST /api/import/stage` already
// decided, server-side, before the SPA sees anything). `isQuickbooksJournal*`
// below is that one branch and nothing more.
//
// Resolving an unmapped account reuses the account-alias screen's OWN
// validation (`aliasModel.validateRow`) rather than re-deriving a second copy
// of it: a QuickBooks account name becomes the alias PATTERN (fixed, not
// user-editable — it is the exact string the export carries) and the user
// types only the REPLACEMENT, but both still have to survive the same rules
// the engine enforces, and `validateRow` already knows them.

import {validateRow, type AliasDraft} from "./aliasModel";
import type {QbDeclareBody, SaveAliasEdit} from "#lib/api/native.js";
import type {
    AliasFile,
    QbAccountListFit,
    QbDateFormat,
    QbFileOrdering,
    QbIdMatches,
    QbKeepAccount,
    QbKeepPlan,
    QbNameMode,
    QbOrdering,
    QbPreview,
    QbTag,
    QbTypeSource,
    StagedFile,
} from "./importTypes";

// ---------------------------------------------------------------------------
// The one branch point: is this staged upload a QuickBooks Journal export?
// ---------------------------------------------------------------------------

/** The exact `format` string `POST /api/import/stage` sends for this pipeline. Nothing here reproduces `qb_journal::detect`. */
export const QB_JOURNAL_FORMAT = "quickbooks-journal";

export function isQuickbooksJournalFormat(format: string): boolean {
    return format === QB_JOURNAL_FORMAT;
}

/** Whether the currently staged file (if any) is a QuickBooks Journal export. */
export function isQuickbooksJournalStage(staged: StagedFile | null): boolean {
    return staged !== null && isQuickbooksJournalFormat(staged.format);
}

// ---------------------------------------------------------------------------
// Whole-book imports: every source the engine stages through the
// QuickBooks pipeline. The engine names the source in the stage's `format`
// (`ImportSource::stage_format` in `book_import.rs`); this table is the label
// a person reads for each. A format not listed here is a statement.
// ---------------------------------------------------------------------------

/** Every whole-book stage `format`, and the source name shown for it. */
export const BOOK_IMPORT_LABELS: Readonly<Record<string, string>> = Object.freeze({
    [QB_JOURNAL_FORMAT]: "QuickBooks",
    qif: "QIF",
    xero: "Xero",
    gnucash: "GnuCash",
    "hledger-csv": "hledger CSV",
    ynab: "YNAB",
    monarch: "Monarch",
    copilot: "Copilot",
});

/** Whether a stage `format` is a whole-book export that the mapping panel handles. */
export function isBookImportFormat(format: string): boolean {
    return Object.hasOwn(BOOK_IMPORT_LABELS, format);
}

/** Whether the currently staged file (if any) is a whole-book export — the panel's own routing question. */
export function isBookImportStage(staged: StagedFile | null): boolean {
    return staged !== null && isBookImportFormat(staged.format);
}

/** The source name for a whole-book stage `format` (`QuickBooks`, `QIF`), or a generic one for a format this build does not know. */
export function bookSourceLabel(format: string): string {
    return isBookImportFormat(format) ? (BOOK_IMPORT_LABELS[format] ?? "book") : "book";
}

/** The panel's heading: `QuickBooks Journal export`, `QIF export`. */
export function bookExportTitle(format: string): string {
    return format === QB_JOURNAL_FORMAT ? "QuickBooks Journal export" : `${bookSourceLabel(format)} export`;
}

/** Where a changed transaction changed, for the "Update transactions that changed in …" option. */
export function bookChangedIn(format: string): string {
    return format === QB_JOURNAL_FORMAT ? "QuickBooks" : "the source app";
}

// ---------------------------------------------------------------------------
// The date-format ambiguity affordance
//
// The engine contract flagged this as needing a UI
// element the original sketch never mentioned: `01/02/2026` is two different
// days depending on a QuickBooks account preference the export does not
// record, and `guess_date_format`'s `ambiguous` flag is the only evidence
// there is. Surfaced, not resolved — there is nothing to DO about it here
// beyond asking the user to look at the sample before committing.
// ---------------------------------------------------------------------------

/** The ambiguity notice, or null when the export contained enough evidence to be sure. */
export function dateFormatNotice(dateFormat: QbDateFormat): string | null {
    if (!dateFormat.ambiguous) return null;
    return (
        `Dates were read as ${dateFormat.format}, but this export doesn't contain a date with a day or month above 12 — the only evidence that ` +
        "settles which is which. Check a few dates in the sample below before committing; if they read wrong, re-export a wider date range."
    );
}

// ---------------------------------------------------------------------------
// Records that can't be read
// ---------------------------------------------------------------------------

/** What an import leaves out, or has left out. */
export function problemsHeading(count: number, imported: boolean): string {
    if (imported) return `${count} ${count === 1 ? "record was" : "records were"} left out, because ${count === 1 ? "it" : "they"} can't be read.`;
    return `${count} ${count === 1 ? "record" : "records"} can't be read, and will be left out.`;
}

// ---------------------------------------------------------------------------
// Resolving unmapped accounts
// ---------------------------------------------------------------------------

/** One unmapped account's mapping row, in the alias editor's own draft shape — reused so it can reuse that editor's validation. */
export function mappingDraft(account: string, replacement: string): AliasDraft {
    return {index: null, pattern: account, replacement, regex: false, deleted: false, locked: false};
}

/** Every problem with one mapping row's typed replacement (or its fixed pattern), in the engine's own words. */
export function mappingProblems(account: string, replacement: string): string[] {
    return validateRow(mappingDraft(account, replacement));
}

/**
 * The `append` edits a "Map accounts" submit sends: one per unmapped account
 * with a non-blank, valid typed replacement.
 *
 * Silently skips a blank or invalid row rather than refusing the whole submit
 * — the user may only have finished typing some of them, and the ones that
 * land still shrink `unmappedAccounts` on the next preview; the ones left
 * blank simply stay listed for a later pass. {@link mappingProblems} is what
 * the form shows inline so a skip is never a silent one.
 */
export function mappingEdits(unmapped: readonly string[], drafts: Readonly<Record<string, string>>): SaveAliasEdit[] {
    return unmapped.reduce<SaveAliasEdit[]>((edits, account) => {
        const replacement = (drafts[account] ?? "").trim();
        if (replacement === "" || mappingProblems(account, replacement).length > 0) return edits;
        edits.push({kind: "append", pattern: account, replacement, regex: false});
        return edits;
    }, []);
}

/** Whether at least one typed row is ready to submit — the "Map accounts" button's own gate. */
export function hasMappingsToSave(unmapped: readonly string[], drafts: Readonly<Record<string, string>>): boolean {
    return mappingEdits(unmapped, drafts).length > 0;
}

/**
 * Which journal file a new alias should be appended to: the first WRITABLE
 * one, in listing order.
 *
 * `GET /api/aliases` lists files root-first (`Journal::source_files` order —
 * see `alias_api.rs`), the same order the account-alias editor defaults its
 * own selection from (`AliasPanel.svelte`'s `files.find(...) ?? files[0]`),
 * so this mirrors that rather than inventing a second "which file" rule. Null
 * when nothing here can be written to at all.
 */
export function defaultAliasTargetFile(files: readonly AliasFile[]): AliasFile | null {
    return files.find((file) => file.writable) ?? null;
}

// ---------------------------------------------------------------------------
// The commit gate
// ---------------------------------------------------------------------------

/** Whether the commit button may be pressed: the preview has answered, and every account it found resolves. */
export function canCommitQbJournal(preview: QbPreview | null): boolean {
    return preview !== null && preview.unmappedAccounts.length === 0;
}

// ---------------------------------------------------------------------------
// Id matching — the same sentence `importModel.idMatchesSummary` writes for
// the CSV path, minus the status-sync half this pipeline never produces (see
// `QbIdMatches`'s own doc comment).
// ---------------------------------------------------------------------------

/**
 * The id-matching section's headline, or null when there is nothing worth a section for (see `importModel.idMatchesSummary`'s own reasoning).
 *
 * `updated` is how many of the conflicting rows a commit replaced; only the rest were left untouched, so only they are counted here.
 */
export function qbIdMatchesSummary(idMatches: QbIdMatches | null, updated = 0): string | null {
    if (idMatches === null) return null;
    const n = idMatches.conflictingTotal - updated;
    if (n <= 0) return null;
    return `${n} row${n === 1 ? "" : "s"} the journal already holds differently — left untouched, since a field disagreement more likely means you edited it on purpose than that the export's data changed.`;
}

// ---------------------------------------------------------------------------
// Post-commit ordering — per file, unlike the CSV path's single target
// ---------------------------------------------------------------------------

/** Which touched files a re-sort should be offered for. */
export function filesNeedingSort(ordering: QbOrdering): readonly QbFileOrdering[] {
    return ordering.files.filter((file) => !file.inOrder);
}

/** The re-sort offer's sentence for one out-of-order file, or null when it is already in order. */
export function qbReorderOffer(file: QbFileOrdering): string | null {
    if (file.inOrder) return null;
    const moves = file.moves.length;
    return `${file.journalId} is no longer in date order — ${moves} transaction${moves === 1 ? "" : "s"} would move.`;
}

// ---------------------------------------------------------------------------
// Naming mode: rename (aliases) or keep (QuickBooks' own names, declared)
// ---------------------------------------------------------------------------

/** The hledger account types, in the order the type picker lists them. */
export const ACCOUNT_TYPE_CHOICES: readonly {readonly letter: string; readonly label: string}[] = Object.freeze([
    {letter: "A", label: "Asset"},
    {letter: "C", label: "Cash"},
    {letter: "L", label: "Liability"},
    {letter: "E", label: "Equity"},
    {letter: "R", label: "Revenue"},
    {letter: "X", label: "Expense"},
    {letter: "V", label: "Conversion"},
    {letter: "G", label: "Gain"},
]);

/** A type letter's name (`X` → `Expense`), or the letter itself when unknown. */
export function accountTypeLabel(letter: string): string {
    return ACCOUNT_TYPE_CHOICES.find((choice) => choice.letter === letter)?.label ?? letter;
}

/** Where a suggested type came from, as the type table says it. */
export function typeSourceLabel(source: QbTypeSource | null): string {
    switch (source) {
        case "list":
            return "Account List";
        case "number":
            return "account number";
        case "sign":
            return "postings";
        case "children":
            return "sub-accounts";
        default:
            return "nothing to go on";
    }
}

/** Tags as a declaration writes them: `kpi: sales-marketing, bsgroup: Credit cards`. Empty when none. */
export function tagsText(tags: readonly QbTag[]): string {
    return tags.map((tag) => `${tag.name}: ${tag.value}`).join(", ");
}

/** The sentence under the mode switch: what each mode writes, and why this one was picked. */
export function modeHelp(preview: Pick<QbPreview, "mode" | "defaultMode">): string {
    const what =
        preview.mode === "keep"
            ? "QuickBooks' own account names are written as they are (made safe to write where needed), each declared with a type you confirm. No aliases."
            : "Each QuickBooks account is mapped to an account of yours with a plain alias, the same mapping the Account Aliases tab edits.";
    const why = preview.mode === preview.defaultMode ? " Picked from this ledger: it already uses these names this way, or it has no transactions yet." : "";
    return what + why;
}

/** The type keep mode declares `account` with: what was picked, else the suggestion, else none. */
export function keptTypeFor(account: QbKeepAccount, picked: Readonly<Record<string, string>>): string | null {
    return picked[account.source] ?? account.type;
}

/** The kept accounts that still have no type. Import (and Declare) wait for every one. */
export function untypedAccounts(accounts: readonly QbKeepAccount[], picked: Readonly<Record<string, string>>): readonly QbKeepAccount[] {
    return accounts.filter((account) => keptTypeFor(account, picked) === null);
}

/** Whether keep mode has anything to write: accounts to declare, or the list's tags for declared ones. */
export function keepHasWork(plan: QbKeepPlan): boolean {
    return plan.accounts.length > 0 || plan.declared.some((account) => account.differs === null && account.addTags.length > 0);
}

/** Whether Declare accounts may be pressed: something to write, and every account typed. */
export function canDeclareKept(plan: QbKeepPlan, picked: Readonly<Record<string, string>>): boolean {
    return keepHasWork(plan) && untypedAccounts(plan.accounts, picked).length === 0;
}

/**
 * The tags shown beside `account`'s type: the list's, while the type is the
 * suggested one (a different type is declared with none, since the list's
 * detail tags describe the list's type).
 */
export function keptTagsFor(account: QbKeepAccount, picked: Readonly<Record<string, string>>): readonly QbTag[] {
    return keptTypeFor(account, picked) === account.type ? account.tags : [];
}

/** Keep mode's declare request: every pending account with its type. Null while any has none. */
export function keepDeclareBody(stageId: string, plan: QbKeepPlan, picked: Readonly<Record<string, string>>): QbDeclareBody | null {
    if (!canDeclareKept(plan, picked)) return null;
    return {
        stageId,
        mode: "keep",
        accounts: plan.accounts.map((account) => ({source: account.source, type: keptTypeFor(account, picked) ?? ""})),
    };
}

/** The commit gate's hint, by mode: what is still in the way. */
export function commitBlockedHint(mode: QbNameMode): string {
    return mode === "keep" ? "Declare every account above, with its type, before importing." : "Map every account above before importing.";
}

/** One line on how the Account List lines up with the export. */
export function accountListSummary(fit: QbAccountListFit): string {
    const parts = [`${fit.accounts} account${fit.accounts === 1 ? "" : "s"} in ${fit.fileName}`];
    if (fit.unused.length > 0) parts.push(`${fit.unused.length} not used by this export`);
    parts.push(
        fit.missing.length === 0
            ? "every export account is in it"
            : `${fit.missing.length} export account${fit.missing.length === 1 ? "" : "s"} missing from it`
    );
    return `${parts.join("; ")}.`;
}
