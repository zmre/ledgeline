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
// What each name becomes is `bookMapping.ts`; what can't be read, `bookProblems.ts`.

import type {
    QbAccountListFit,
    QbDateFormat,
    QbFileOrdering,
    QbIdMatches,
    QbKeepAccount,
    QbKeepPlan,
    QbListType,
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

/** `%m/%d/%Y` as a person says it. */
function dateOrder(format: string): string {
    if (format.startsWith("%m")) return "the month first, so 02/03 is February 3";
    if (format.startsWith("%d")) return "the day first, so 02/03 is 2 March";
    return `as ${format}`;
}

/** The ambiguity notice, or null when the export contained enough evidence to be sure. */
export function dateFormatNotice(dateFormat: QbDateFormat): string | null {
    if (!dateFormat.ambiguous) return null;
    return (
        `Every date in this file could be read two ways. They were read with ${dateOrder(dateFormat.format)}. Look at a few under What will be ` +
        "written. If they are wrong, export more months: any day after the 12th settles it."
    );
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
            return "a guess from its entries";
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

/** What the Account List says a name is: `Expense (Travel), kpi: travel`. */
export function listTypeWords(listed: QbListType): string {
    const detail = listed.detailType === null ? "" : ` (${listed.detailType})`;
    return `${accountTypeLabel(listed.type)}${detail}${listed.tags.length > 0 ? `, ${tagsText(listed.tags)}` : ""}`;
}

/** The sentence under the mode switch: what each mode writes, and why this one was picked. */
export function modeHelp(preview: Pick<QbPreview, "mode" | "defaultMode">): string {
    const what =
        preview.mode === "keep"
            ? "QuickBooks' own account names are written as they are (made safe to write where needed), each declared with a type you confirm."
            : "Each QuickBooks account becomes an account of yours, and Import remembers which for next time.";
    const why = preview.mode === preview.defaultMode ? " Picked from this ledger: it already uses these names this way, or it has no transactions yet." : "";
    return what + why;
}

/** The type keep mode declares `account` with: what was picked, else the suggestion, else none. */
export function keptTypeFor(account: QbKeepAccount, picked: Readonly<Record<string, string>>): string | null {
    return picked[account.source] ?? account.type;
}

/** The kept accounts that still have no type. Import waits for every one. */
export function untypedAccounts(accounts: readonly QbKeepAccount[], picked: Readonly<Record<string, string>>): readonly QbKeepAccount[] {
    return accounts.filter((account) => keptTypeFor(account, picked) === null);
}

/** The kept accounts whose type is only a guess, from which way their entries go, and that nobody has picked one for. */
export function guessedAccounts(accounts: readonly QbKeepAccount[], picked: Readonly<Record<string, string>>): readonly QbKeepAccount[] {
    return accounts.filter((account) => account.typeSource === "sign" && picked[account.source] === undefined);
}

/** Beside Import, in keep mode: the types that are only guesses. Null when there are none. */
export function guessedNote(count: number): string | null {
    if (count === 0) return null;
    return count === 1 ? "1 type is a guess, which goes in as shown." : `${count} types are guesses, which go in as shown.`;
}

/** Whether keep mode has anything to write: accounts to declare, or the list's tags for declared ones. */
export function keepHasWork(plan: QbKeepPlan): boolean {
    return plan.accounts.length > 0 || plan.declared.some((account) => account.differs === null && account.addTags.length > 0);
}

/**
 * The tags shown beside `account`'s type: the list's, while the type is the
 * suggested one (a different type is declared with none, since the list's
 * detail tags describe the list's type).
 */
export function keptTagsFor(account: QbKeepAccount, picked: Readonly<Record<string, string>>): readonly QbTag[] {
    return keptTypeFor(account, picked) === account.type ? account.tags : [];
}

/** The commit gate's hint, by mode: what is still in the way. */
export function commitBlockedHint(mode: QbNameMode): string {
    return mode === "keep" ? "Pick a type for every account above first." : "Every name needs an account first.";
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
