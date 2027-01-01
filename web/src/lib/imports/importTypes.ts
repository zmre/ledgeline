// Domain types for the New Transactions flow, decoded from the
// engine's `/api/import/*` and `/api/prefs` wire by nativeDecode.ts.
//
// They mirror the engine's import wire contract field by
// field, with the same two departures `imports/types.ts` already makes from the
// rules wire:
//
//   1. An OMITTED key becomes an explicit `null`. "The format did not volunteer
//      a statement balance" and "there is no balance" are the same fact to the
//      UI and it must render it as one; a key that is sometimes missing is not.
//   2. Nothing here carries a path in the filesystem sense. `journalId`,
//      `csvPath` and a candidate `id` are all relative to the include root,
//      exactly as a rules `id` is, and the engine never sends an absolute one.
//
// No Svelte/DOM imports: these are read by `importModel.ts`, which is the pure
// node-tested half of this screen.

import type {StagedRecords, StagedTxn} from "./reviewTypes";

/** Why hledger cannot be used. `timedOut` is the variant `HledgerError` gained for timeouts. */
export type HledgerUnavailableReason = "notFound" | "tooOld" | "unrunnable" | "timedOut";

/**
 * Whether the engine can run hledger at all, and what to say when it cannot.
 *
 * `message` is the engine's own sentence and is what the banner shows; `reason`
 * only picks the remedy (a path control for `notFound`, an upgrade note for
 * `tooOld`). An unrecognised reason decodes to `null` rather than throwing —
 * losing the whole screen over a reason string we do not know would hide the one
 * message that tells the user what to fix.
 */
export interface HledgerStatus {
    readonly available: boolean;
    /** hledger's own `--version` display ("1.52"), or null when it could not be run. */
    readonly version: string | null;
    readonly reason: HledgerUnavailableReason | null;
    readonly message: string | null;
}

/** One journal file an import may be written into. Ranked by the engine; `label` decides nothing. */
export interface JournalTarget {
    /** Path relative to the include root, forward slashes. THIS is the handle every route takes. */
    readonly id: string;
    readonly label: string;
    readonly txnCount: number;
    /** ISO `YYYY-MM-DD`, or null for a file holding no transactions (an `account`/`P` directives file). */
    readonly lastTxnDate: string | null;
    readonly isRoot: boolean;
    /** False ⇒ a symlink, a non-regular file, or outside the include root. Offered but not selectable. */
    readonly writable: boolean;
}

/** Why an alias is not handed to hledger for an import. */
export type AliasRefusal = "scoped" | "empty" | "control" | "tooLong" | "limit" | "stale";

/** Why an alias line is presented read-only. */
export type AliasLock = "commentLike" | "empty" | "delimiter" | "control" | "tooLong";

/**
 * One `alias` directive in the journal.
 *
 * Two verdicts, and they are genuinely independent — which is why they are two
 * pairs of fields rather than one. `forwarded` is "will an import use this";
 * `editable` is "will the GUI rewrite this line". An alias with a `;` in it is
 * forwarded but not editable (hledger reads the `;` as part of the account name,
 * so we show the line rather than cement that reading); one closed by
 * `end aliases` is editable but not forwarded.
 */
export interface AliasEntry {
    /** The file it is declared in, relative to the include root. */
    readonly journalId: string;
    /** 0-based position among that FILE's alias lines — the handle a save names. */
    readonly index: number;
    /** 1-based line number in that file. */
    readonly line: number;
    /** The pattern as written, without a regex's slashes. */
    readonly pattern: string;
    readonly replacement: string;
    /** Whether the pattern is the `/REGEX/` form. */
    readonly regex: boolean;
    readonly forwarded: boolean;
    readonly refusal: AliasRefusal | null;
    readonly refusalMessage: string | null;
    readonly editable: boolean;
    readonly lock: AliasLock | null;
    readonly lockMessage: string | null;
}

/** One journal file's alias lines, and the revision a save must echo. */
export interface AliasFile {
    readonly journalId: string;
    readonly label: string;
    /** Echo this back in a save to prove the edit is against these bytes. */
    readonly revision: string;
    readonly writable: boolean;
    readonly aliases: readonly AliasEntry[];
}

/** `GET /api/aliases` — every alias the open journal declares. */
export interface AliasListing {
    readonly editable: boolean;
    readonly files: readonly AliasFile[];
}

/** An alias whose name moves, or moved, onto its account. */
export interface MovedAlias {
    readonly name: string;
    readonly account: string;
}

/** An alias that stays, and why. */
export interface KeptAlias extends MovedAlias {
    /** A sentence. */
    readonly message: string;
}

/** `GET`/`POST /api/import/original-names`: names kept on the accounts instead of in aliases. */
export interface AliasMove {
    readonly moved: readonly MovedAlias[];
    readonly kept: readonly KeptAlias[];
}

/** `GET /api/import/capabilities` — what this screen may offer at all. */
/** The engine imports run on: Ledgeline's own rules engine, or hledger when the hidden `engine` preference asks for it. */
export type ImportEngine = "native" | "hledger";

export interface ImportCapabilities {
    /** `native` needs no hledger; a rules file it refuses still goes to hledger when there is one. */
    readonly engine: ImportEngine;
    readonly hledger: HledgerStatus;
    /** Lowercase extensions, no dots: `["csv","tsv","ofx",…]`. Drives the picker's `accept`. */
    readonly formats: readonly string[];
    readonly journals: readonly JournalTarget[];
    /** Every `alias` the journal declares, in file order. Empty for most journals. */
    readonly aliases: readonly AliasEntry[];
    /** False ⇒ no journal is bound to an editor, so nothing here can be written. */
    readonly editable: boolean;
}

/**
 * Something the conversion DECIDED rather than read — a judgement call the user
 * is entitled to see. One variant per `convert::ConvertNote`, tagged by `kind`.
 */
export type ConvertNote =
    | {readonly kind: "sheetChosen"; readonly name: string; readonly of: number}
    | {readonly kind: "statementChosen"; readonly of: number}
    | {readonly kind: "datesFromSerial"; readonly count: number}
    | {readonly kind: "encodingGuessed"; readonly label: string}
    | {readonly kind: "delimiterSniffed"; readonly delimiter: string}
    | {readonly kind: "preambleSkipped"; readonly lines: number}
    | {readonly kind: "trailerSkipped"; readonly lines: number}
    | {readonly kind: "blankRowsDropped"; readonly count: number}
    | {readonly kind: "raggedRows"; readonly count: number}
    | {readonly kind: "balanceMismatch"; readonly expected: string; readonly computed: string}
    | {
          readonly kind: "receiptsSkipped";
          /** The first few rejected receipts, by name. */
          readonly receipts: readonly SkippedReceipt[];
          /** Rejected receipts beyond `receipts`, counted rather than named. */
          readonly more: number;
          /** Emails in the upload that are not Apple receipts at all. */
          readonly notReceipts: number;
      };

/**
 * An Apple receipt email left out of an upload: `label` is "2026-10-18
 * MABC123XYZ" (or the email's name when even that could not be read), `reason`
 * the importer's own words.
 */
export interface SkippedReceipt {
    readonly label: string;
    readonly reason: string;
}

/** The first rows of the converted CSV, as a table. */
export interface StagePreview {
    readonly header: readonly string[] | null;
    readonly rows: readonly (readonly string[])[];
    /** Rows in the WHOLE conversion, not in `rows` — `rows` is capped by `truncated`. */
    readonly rowCount: number;
    readonly truncated: boolean;
}

/** What the source format volunteered about the statement as a whole. Every field is optional. */
export interface StatementMeta {
    /** Masked to the last four characters by the engine; never a full account number. */
    readonly accountHint: string | null;
    readonly currency: string | null;
    /** Verbatim decimal TEXT — never parsed to a number on this side (convention #1). */
    readonly ledgerBalance: string | null;
    readonly balanceAsOf: string | null;
}

/**
 * One account of an upload that holds several — a "download all accounts"
 * `.qbo`/`.ofx`. Each is its own import, with its own rules file and its own CSV.
 */
export interface StatementChoice {
    /** Masked to the last four characters by the engine. */
    readonly accountHint: string | null;
    /** As the bank wrote it: `CHECKING`, `SAVINGS`, `CREDITLINE`, or `CREDITCARD`. */
    readonly accountType: string | null;
    readonly currency: string | null;
    /** Verbatim decimal TEXT, as `StatementMeta.ledgerBalance`. */
    readonly ledgerBalance: string | null;
    readonly transactions: number;
}

/** One transaction a rules file would produce, rendered by the engine for display only. */
export interface ProposedTxn {
    readonly date: string;
    readonly description: string;
    /** Pre-rendered posting lines. Text, not amounts — nothing here is ever summed. */
    readonly postings: readonly string[];
}

/**
 * The counts behind a candidate's score.
 *
 * The first five are the ones the contract's example carries and are required.
 * The last three exist on `matching::Signals` but are absent from the contract's
 * literal, so they decode to `null` = "this engine did not send it" rather than
 * to a made-up `0`/`false` that would read as a real measurement.
 */
export interface CandidateSignals {
    readonly txns: number;
    readonly postings: number;
    /** Fact 4: a posting hledger accepted with no amount at all. Silently broken. */
    readonly amountlessPostings: number;
    /** Fact 4: amounts with no commodity form a SEPARATE commodity, so the `$` balance never moves. */
    readonly bareCommodityAmounts: number;
    /** hledger's `expenses:unknown` / `income:unknown` fallback fired this many times. */
    readonly unknownAccounts: number;
    readonly emptyDescriptions: number | null;
    readonly columnCountMatches: boolean | null;
    readonly headerMatchesSource: boolean | null;
}

/** One ranked `*.rules` file, scored against the staged data. */
export interface RulesCandidate {
    /** The rules-file handle — the same id `/api/rules` uses. */
    readonly id: string;
    readonly label: string;
    /** 0.0..=1.0. Rendered as a percentage; never compared for equality. */
    readonly score: number;
    readonly signals: CandidateSignals;
    readonly sample: readonly ProposedTxn[];
    /**
     * The rules file's own top-level `account1` — the account every imported
     * posting lands in, and so the account a statement balance is a balance OF.
     * The balance field defaults to it. Null when the file declares none.
     */
    readonly account1: string | null;
    /** The file's top-level `account2`, on the same terms. */
    readonly account2: string | null;
}

/** The destinations the engine suggests. `journalId` is null when the journal offered none. */
export interface StageDefaults {
    readonly csvPath: string;
    /**
     * The CSV named after the UPLOAD (per account, for a multi-account one),
     * never after a rules file — what a new rules file is named from when
     * `csvPath` already names an existing one.
     */
    readonly uploadCsvPath: string;
    readonly journalId: string | null;
}

/** `POST /api/import/stage` — the converted file, its preview, and the rules files that fit it. */
export interface StagedFile {
    /** Opaque token. NOT a path, and never resolvable to one by arithmetic. */
    readonly stageId: string;
    /** The detected `SourceFormat`, lowercase ("ofx", "xlsx", …). */
    readonly format: string;
    readonly preview: StagePreview;
    readonly statement: StatementMeta | null;
    /** Every account of a multi-account upload, in file order. EMPTY when it held one. */
    readonly statements: readonly StatementChoice[];
    /** Which of `statements` this stage converted. Zero when there is one. */
    readonly statementIndex: number;
    readonly notes: readonly ConvertNote[];
    /**
     * Notes whose `kind` this build does not know, counted rather than dropped.
     *
     * Not a wire field — the decoder's own tally. A note is advisory and carries
     * no echo obligation (unlike a rules item, where an unknown `kind` THROWS
     * because the editor would otherwise claim an id it cannot render), so a
     * newer engine adding a variant must not cost the user the whole import.
     * Saying "1 note this build doesn't understand" is the honest middle.
     */
    readonly unknownNoteCount: number;
    /**
     * Ranked best-first at staging. EMPTY is a legitimate answer — see
     * `noCandidates`. Refreshed in place later (see `mergeCandidates`), so
     * after a rules edit the order is the one on screen, not a ranking.
     */
    readonly candidates: readonly RulesCandidate[];
    /**
     * An opaque token for the rules files the cards were ranked over: each
     * card's file and its includes, and which rules files exist. Compared for
     * equality only, against `POST /api/import/rules-revision`; a different
     * answer there means the cards are out of date. Null from an engine that
     * cannot rank them again, and for a whole-book export, which has no cards.
     */
    readonly candidatesRevision: string | null;
    readonly defaults: StageDefaults;
}

/** `POST /api/import/rules-revision`, decoded. */
export interface RulesRevisions {
    /** The dry run's rules files as they are now; compare with `DryRunOk.rulesRevision`. */
    readonly rulesRevision: string | null;
    /** The candidate cards' rules files as they are now; compare with `StagedFile.candidatesRevision`. */
    readonly candidatesRevision: string | null;
}

/** `POST /api/import/candidates`, decoded. */
export interface CandidatesRefresh {
    /** Best first, or null when the revision asked about was still current and nothing was ranked. */
    readonly candidates: readonly RulesCandidate[] | null;
    readonly candidatesRevision: string;
}

/**
 * Rows `.latest` dropped, which hledger does SILENTLY.
 *
 * State lives beside the data file, keyed to its name, and holds the newest
 * imported date; a row older than that vanishes from the import with no mention
 * anywhere in hledger's output. Surfacing this is a definition-of-done item.
 */
export interface SkippedRows {
    readonly olderThan: string;
    readonly count: number;
}

/**
 * Statement balance vs. what the journal plus the proposed entries compute to.
 *
 * All four fields are decimal TEXT computed by the engine (by concatenation —
 * fact 3 — never two `-f` flags). Nothing on this side parses them: `matches` is
 * the engine's verdict and `difference` is its arithmetic.
 */
export interface BalanceCheck {
    readonly statement: string;
    readonly computed: string;
    readonly matches: boolean;
    /**
     * `statement - computed`, or null when the engine could not subtract them.
     *
     * A multi-commodity balance is the case that produces null: there is no one
     * number to report a gap as. The mismatch is still real and still shown —
     * only the size of it is unavailable, which is why `matches` is a separate
     * field rather than something derived from this one being "0.00".
     */
    readonly difference: string | null;
    /** The day it is the balance of. */
    readonly date: string | null;
    /** What else the engine has to say of it, as sentences. */
    readonly note: string | null;
}

/** One clearing status a re-downloaded statement moved: an authorization hold that settled. */
export interface StatusChange {
    /** The row id, as the rules file wrote it (`comment id:%fitid`). */
    readonly id: string;
    /** What the journal says today: `unmarked`, `pending` or `cleared`. */
    readonly from: string;
    /** What this statement says. */
    readonly to: string;
    /**
     * Whether it was actually written. Always false on a dry run, which
     * previews and writes nothing. On a commit, false only for a match outside
     * the file this import writes to — syncing into some other included file
     * would write somewhere this request had neither checked nor could undo.
     */
    readonly applied: boolean;
}

/** One field a conflicting row disagrees on. */
export interface FieldDiff {
    /** What disagrees: `date`, `description`, `posting 2 amount`, … */
    readonly field: string;
    /** What the journal says today. */
    readonly existing: string;
    /** What this statement proposes. */
    readonly incoming: string;
}

/** One row the journal already holds differently — the hand-edit this feature exists to protect. */
export interface Conflict {
    /** The row id, as the rules file wrote it. */
    readonly id: string;
    /**
     * The journal transaction carrying this id (its tindex), for showing it
     * whole or opening it. Good for the journal generation the answer was
     * computed against only. Null from an engine that predates it.
     */
    readonly index: number | null;
    /** Every disagreement, in field order. */
    readonly diffs: readonly FieldDiff[];
}

/** A whole-book import's conflict: also what a person recognises it by, and whether it can be replaced. */
export interface QbConflict extends Conflict {
    /** The journal copy's date and description. */
    readonly date: string;
    readonly description: string;
    /**
     * Whether "Use the export's" would replace anything: false when more than
     * one journal transaction carries the id, or when only the status, code or
     * note differ (a replacement keeps the journal's).
     */
    readonly updatable: boolean;
}

/**
 * What matching this statement's rows against the journal by id found, or null
 * when the rules file declares no id (`comment id:%fitid` — see `docs/development/imports-internals.md`).
 *
 * Never an empty object when present: "there is no id to match on" and "there
 * is, and nothing matched" are different facts, and this type lets the UI tell
 * them apart. An id match may keep a row OUT of the import (already held) or
 * sync a clearing status; it never does anything else — a conflicting row is
 * reported and left exactly as the user wrote it, never overwritten, on the
 * premise that a field disagreement more likely means the journal was hand-
 * edited on purpose than that the bank's own data changed.
 */
export interface IdMatches {
    /** Rows no transaction in the journal claims. Imported as usual. */
    readonly new: number;
    /** Rows the journal already holds, identically. Not imported, not edited. */
    readonly unchanged: number;
    /** Status flips this statement would make (or, on commit, did make). */
    readonly statusChanged: readonly StatusChange[];
    /** How many there are — `statusChanged` may be capped by the engine. */
    readonly statusChangedTotal: number;
    /** Rows the journal holds differently in some way a status flip can't express. */
    readonly conflicting: readonly Conflict[];
    /** How many there are — `conflicting` may be capped by the engine. */
    readonly conflictingTotal: number;
    /** What the rows the journal holds are missing of this statement; on a commit asked to fill it in, what they got. Null from an older engine. */
    readonly fill: (FillCounts & {readonly list: readonly FoundEntry[]}) | null;
}

/** What entries imported before are missing of what their file says, counted. */
export interface FillCounts {
    /** Entries that get a note, a number, a class or a tag. */
    readonly entries: number;
    readonly notes: number;
    readonly checkNumbers: number;
    readonly classes: number;
    readonly tags: number;
    /** What the file says and an entry doesn't get, because it has something else there. */
    readonly kept: number;
    /** Entries that would gain something, in a file Ledgeline doesn't change. */
    readonly notEditable: number;
}

/** One thing an entry gains, or doesn't because something else is there. */
export interface FoundDetail {
    readonly kind: "note" | "check-number" | "class" | "tag";
    readonly text: string;
    /** The account of the line it is about, or null for the entry. */
    readonly account: string | null;
}

/** An entry imported before, and what its file says that it doesn't. */
export interface FoundEntry {
    readonly index: number;
    readonly date: string;
    readonly description: string;
    readonly added: readonly FoundDetail[];
    readonly kept: readonly FoundDetail[];
    readonly editable: boolean;
}

/** What an account gains. */
export interface FoundAccount {
    readonly account: string;
    readonly note: string | null;
    /** `tax: Schedule A`. */
    readonly tags: readonly string[];
}

/** `POST /api/import/qb-journal/{stageId}/details`: one page of the entries a fill changes, and every account it does. */
export interface FoundPage {
    /** How many entries there are on every page together. */
    readonly total: number;
    readonly entries: readonly FoundEntry[];
    readonly accounts: readonly FoundAccount[];
}

/** A new entry of a file, and the entry of the journal that it looks like. */
export interface SimilarEntry {
    readonly id: string;
    readonly date: string;
    readonly description: string;
    readonly amount: string;
    /** The account both move. */
    readonly account: string;
    readonly existing: {readonly index: number; readonly date: string; readonly description: string; readonly amount: string};
    /** What the two have in common. `transfer`: they may be the two sides of one. */
    readonly same: readonly ("payee" | "date" | "amount" | "transfer")[];
    /** The new one takes the place of the journal's when they are the same, so it is added all the same. */
    readonly replaces: boolean;
    /** The new one isn't added unless the user says that it is another. */
    readonly leftOut: boolean;
    /** What saying that they are the same does, in a sentence or a few. */
    readonly ifSame: string;
}

/** `POST /api/import/qb-journal/{stageId}/similar`: one page of them. */
export interface SimilarPage {
    /** How many there are on every page together. */
    readonly total: number;
    readonly entries: readonly SimilarEntry[];
}

/** What filling in missing details changes, or changed, in the entries and accounts a journal has. */
export interface BookFill extends FillCounts {
    /** Accounts that get a note or a tax tag. */
    readonly accounts: number;
    /** Lines newly recorded as reconciled. */
    readonly marked: number;
    /** What is recorded of what the source says is reconciled, once it is filled in. */
    readonly reconciled: readonly QbReconciled[];
    readonly reconciledNotes: readonly string[];
}

/** A successful dry run: what hledger would write, and everything that must be seen before it is. */
export interface DryRunOk {
    readonly ok: true;
    /** hledger's stdout, VERBATIM — valid, re-parseable journal text. */
    readonly entries: string;
    readonly count: number;
    /** hledger's stderr status line, verbatim ("would import 3 new transactions from bank.csv:"). */
    readonly status: string;
    readonly skipped: SkippedRows | null;
    readonly balance: BalanceCheck | null;
    /**
     * What the journal's aliases did to THESE entries, or null when none is in
     * force. See {@link AliasEffect}.
     */
    readonly aliases: AliasEffect | null;
    /**
     * The `ledgeline import …` line that reproduces this import from a terminal,
     * built by the engine's own argv builder — the same one `ledgeline import`
     * is parsed into, so what it says and what it does cannot drift.
     *
     * Carries relative handles only, so it is run from the journal's own
     * directory (which is what the panel says beside it). Not {@link CliParity},
     * which asks a different question about a different `cli`.
     */
    readonly cliCommand: string;
    /** What matching this statement against the journal by id found. See {@link IdMatches}. */
    readonly idMatches: IdMatches | null;
    /**
     * Every transaction in `entries`, in order, as a review card:
     * the row as it now reads (overrides applied), keyed by its generated
     * text's fingerprint. Empty from an engine that predates review.
     */
    readonly txns: readonly StagedTxn[];
    /** The raw CSV record behind each of `txns`, for the rule builder. */
    readonly records: StagedRecords;
    /** How many review overrides the engine applied to produce `entries`. */
    readonly overrides: number;
    /** "plus 2 reviewed edits" beside the equivalent command line, or null when there are none. */
    readonly cliNote: string | null;
    /**
     * An opaque token for the rules files this run read (the chosen file and
     * everything it `include`s), compared for equality only against
     * `POST /api/import/rules-revision`. A different answer there means the
     * rules changed under this preview. Null from an engine that predates it.
     */
    readonly rulesRevision: string | null;
    /**
     * Why id matching is off although the rows carry an `id:` tag: the engine's
     * parser could not read hledger's proposal (its error). A commit of this
     * import is refused, since it could not keep already-held rows out. Null
     * otherwise.
     */
    readonly idMatchingUnavailable: string | null;
    /** Why `txns` is empty although there are entries: the proposal could not be read back for review. Null otherwise. */
    readonly reviewUnavailable: string | null;
    /** CSV records the rules file itself dropped (an `if … skip`, an `end`), or null when none were. */
    readonly skippedByRules: number | null;
    /** Which of the file's own check numbers and memos the rules file uses, or null when it has none, or no lines to count. */
    readonly arrival: Arrival | null;
    /** The reconciled periods new rows are dated in, and what a write does there. An account can have several. */
    readonly corrected: readonly CorrectedPeriod[];
    /**
     * Why a write would import nothing: a balance would be wrong. Null when
     * none would. The write is still offered, because the answer can be out of
     * date and the server looks again.
     */
    readonly refused: string | null;
}

/** A reconciled period that an import adds entries to. */
export interface CorrectedPeriod {
    readonly account: string;
    /** The statement's date. */
    readonly date: string;
    /** All of it in words, account and date too. */
    readonly message: string;
}

/** One account rewrite an alias performed on this import. */
export interface AliasRename {
    /** The account the rules file produced. */
    readonly from: string;
    /** The account the import will actually write. */
    readonly to: string;
}

/**
 * The account rewrites the forwarded aliases performed on this import.
 *
 * MEASURED by the engine, not inferred: it repeats the same dry run with no
 * `--alias` and diffs the two proposals, so these are hledger's own answer
 * rather than anyone's reimplementation of its regex engine.
 *
 * `renames` empty means the aliases matched nothing in this statement, which is
 * the screen's cue to stay quiet.
 */
export interface AliasEffect {
    readonly forwarded: number;
    readonly renames: readonly AliasRename[];
    /** Whether this same import, run from a terminal, would come out the same. */
    readonly cli: CliParity;
}

/** Why an alias cannot be written into a config file. */
export type ConfRefusalReason = "comment" | "replacementWhitespace" | "replacementBackslash" | "patternBracket" | "patternBackslash" | "patternSlash";

/** One alias that cannot be expressed in a config file, with the engine's reason. */
export interface ConfRefusal {
    readonly pattern: string;
    readonly replacement: string;
    readonly reason: ConfRefusalReason | null;
    readonly message: string;
}

/**
 * Would a plain command-line `hledger import` produce these accounts too?
 *
 * The question is real, not rhetorical. An `alias` directive in a journal is NOT
 * applied to an imported CSV — Ledgeline forwards it as `--alias`, which is the
 * only way it can reach one — so the same statement, the same rules file and the
 * same journal give a terminal `hledger import` different account names. An
 * `hledger.conf` closes that, because it applies to every hledger command.
 *
 * `matches` is the ENGINE's measurement, on the same principle as
 * {@link AliasEffect}'s renames: it repeats the import with exactly the aliases a
 * config file supplies and diffs the two proposals. Nothing compares alias
 * strings to decide it, so a user who hand-wrote an equivalent mapping in a
 * spelling of their own gets silence rather than a lecture.
 */
export interface CliParity {
    readonly matches: boolean;
    /** Command-line answer → Ledgeline's. Empty when `matches`. */
    readonly differences: readonly AliasRename[];
    /** The config in force, relative to the journal's directory (`hledger.conf`, `../hledger.conf`). Never absolute. */
    readonly confPath: string | null;
    /** It sits above the journal's directory, so the engine reads it and will not write it. */
    readonly confOutside: boolean;
    /** A command word the config forces on every hledger run, which breaks all of them. Null normally. */
    readonly confHijackedBy: string | null;
    /** How many of the config's aliases are past what one import is given — a terminal applies them, this import does not. 0 normally. */
    readonly confUnforwarded: number;
    /** The `--alias` lines the fix would add, shown before it is pressed — the conversion widens what matches. */
    readonly additions: readonly string[];
    readonly refusals: readonly ConfRefusal[];
    /** Echo this when installing the fix. Empty string is the revision of "no file yet". */
    readonly revision: string;
    readonly writable: boolean;
}

/** `POST /api/import/hledger-conf` — what the one-click fix wrote. */
export interface ConfWritten {
    readonly confPath: string;
    readonly created: boolean;
    readonly added: readonly string[];
    readonly revision: string;
}

/** A failed dry run. `stderr` is rendered verbatim in a `<pre>` and NEVER paraphrased. */
export interface DryRunFailed {
    readonly ok: false;
    readonly stderr: string;
    /** As `DryRunOk.rulesRevision`: an edit that fixes the rules file re-runs a refused preview too. */
    readonly rulesRevision: string | null;
}

export type DryRunResult = DryRunOk | DryRunFailed;

/** One transaction the re-sort would move, for the diff the user confirms. */
export interface SortMove {
    readonly date: string;
    readonly description: string;
    readonly fromLine: number;
    readonly toLine: number;
}

/** `hledger check ordereddates`, plus the plan that would fix it. */
export interface OrderingReport {
    readonly inOrder: boolean;
    readonly moves: readonly SortMove[];
    /** Transactions the `autoSortJournal` preference's re-sort already moved; 0 when it is off or nothing was out of order. */
    readonly sorted: number;
}

/**
 * `POST /api/import/commit` — what was written.
 *
 * `journalWritten` is null for the Save-CSV-only path (no rules file chosen, so
 * no `hledger import` ran and no journal was touched); `imported` is 0 and
 * `ordering` is vacuously in order there.
 */
export interface CommitResult {
    readonly csvWritten: string;
    readonly journalWritten: string | null;
    readonly imported: number;
    readonly ordering: OrderingReport;
    /**
     * What matching this statement against the journal by id found, or null
     * when the rules file declares no id. See {@link IdMatches}. Unlike the
     * dry run's copy, `statusChanged[].applied` here reports what was actually
     * written, and `entries`/`imported` above are already net of it.
     */
    readonly idMatches: IdMatches | null;
    /** Review overrides applied to the appended entries (0 on the Save-CSV path). */
    readonly overrides: number;
    /** Existing journal transactions edited in the same write. */
    readonly journalEdited: number;
    /** As {@link DryRunOk.arrival}, looked for in the journal as saved. */
    readonly arrival: Arrival | null;
    /** As {@link DryRunOk.corrected}, of those that were. */
    readonly corrected: readonly CorrectedPeriod[];
    /** Why `arrival` couldn't be worked out, though the import was written. */
    readonly arrivalFailed: string | null;
}

/** `POST /api/import/sort` — how many transactions the confirmed re-sort moved. */
export interface SortResult {
    readonly moved: number;
}

/** `GET`/`PUT /api/prefs`. */
export interface Prefs {
    readonly hledgerPath: string | null;
}

// ---------------------------------------------------------------------------
// QuickBooks Online Journal import
//
// `StagedFile.format === "quickbooks-journal"` is the ONLY branch point this
// screen is allowed to make;
// everything below is what the two dedicated routes,
// `GET`/`POST /api/import/qb-journal/*`, say once that branch is taken.
// `crates/ledgeline-server/src/qb_journal_api.rs`'s `Wire*` structs are the
// ground truth these mirror field by field.
// ---------------------------------------------------------------------------

/** hledger's own `%m/%d/%Y`-style guess, and whether the export gave enough evidence to be sure. */
export interface QbDateFormat {
    readonly format: string;
    /** True when nothing in the export rules out the other reading (day/month swapped). */
    readonly ambiguous: boolean;
}

/** One parsed QuickBooks transaction, flattened for display — text only, nothing here is summed. */
export interface QbSample {
    readonly id: string;
    readonly date: string;
    readonly description: string;
    readonly postings: readonly string[];
}

/**
 * What matching this export's transactions against the journal by id found —
 * the QuickBooks-import analogue of {@link IdMatches}. No `statusChanged`:
 * every transaction this pipeline builds is unmarked, so a status difference
 * from a hand-marked one is folded into `conflicting` rather than reported as
 * a sync (see `WireQbIdMatches`'s doc comment in `qb_journal_api.rs`).
 */
export interface QbIdMatches {
    readonly new: number;
    readonly unchanged: number;
    readonly conflicting: readonly QbConflict[];
    readonly conflictingTotal: number;
}

/**
 * How a QuickBooks import names accounts: `rename` maps each QuickBooks
 * account through the journal's aliases; `keep` writes QuickBooks' own names
 * and declares each with a type.
 */
export type QbNameMode = "rename" | "keep";

/** Where a suggested account type came from: the Account List, the account number, the postings' sign, or the account's children. */
export type QbTypeSource = "list" | "number" | "sign" | "children";

/** One tag an `account` declaration carries (`kpi: sales-marketing`). */
export interface QbTag {
    readonly name: string;
    readonly value: string;
}

/** The QuickBooks Account List held with the export, and how it lines up with it. */
export interface QbAccountListFit {
    readonly fileName: string;
    /** How many accounts the list names. */
    readonly accounts: number;
    /** List accounts the export never posts to (nor under). */
    readonly unused: readonly string[];
    /** Export accounts the list doesn't name: their types fall back to the number and the postings. */
    readonly missing: readonly string[];
}

/** One account keep mode would declare. */
export interface QbKeepAccount {
    /** The name in the export. */
    readonly source: string;
    /** The account it is written as (made safe to write). */
    readonly name: string;
    /** Nothing posts to it directly; it is a parent of an account that does. */
    readonly parentOnly: boolean;
    /** The suggested hledger type letter (`A L E R X C V G`), or null when nothing suggests one. */
    readonly type: string | null;
    readonly typeSource: QbTypeSource | null;
    readonly qbType: string | null;
    readonly detailType: string | null;
    /** Tags written beside the suggested type (none when another type is picked). */
    readonly tags: readonly QbTag[];
    /** The list's Description, written as the declaration's note. */
    readonly note: string;
}

/** An account the journal already declares that the Account List would add tags to, or disagrees with. */
export interface QbKeepDeclared {
    readonly source: string;
    readonly name: string;
    readonly addTags: readonly QbTag[];
    /** Why the list's type is not used: the declaration says otherwise. */
    readonly differs: string | null;
}

/** Keep mode's plan. */
export interface QbKeepPlan {
    readonly accounts: readonly QbKeepAccount[];
    readonly declared: readonly QbKeepDeclared[];
    /** Export accounts an alias already maps; those keep their mapping. */
    readonly aliased: number;
    /** Every export account whose name had to change to be written. */
    readonly sanitized: readonly {readonly from: string; readonly to: string}[];
}

/** Rename mode with an Account List: what a NEW target account of a QuickBooks account would be declared with. */
export interface QbListType {
    readonly type: string;
    readonly qbType: string;
    readonly detailType: string | null;
    readonly tags: readonly QbTag[];
    readonly note: string;
}

/**
 * `POST /api/import/qb-journal/{stageId}/preview` — a staged export's parsed groups,
 * its date-format guess, and which accounts are still unmapped.
 *
 * Read-only and idempotent: asking again with more answers is how
 * `unmappedAccounts` shrinks, and `idMatches` goes from null to populated
 * once it is empty.
 */
export interface QbPreview {
    readonly stageId: string;
    /** The mode this preview was built in. */
    readonly mode: QbNameMode;
    /** The mode the journal suggests: the names it already uses, else keep for a ledger with no transactions. */
    readonly defaultMode: QbNameMode;
    /** Keep mode is offered: QuickBooks only. */
    readonly canKeep: boolean;
    /** The Account List given with the export, or null. */
    readonly accountList: QbAccountListFit | null;
    /** Keep mode's plan; null in rename mode. In keep mode `unmappedAccounts` lists the accounts still to declare. */
    readonly keep: QbKeepPlan | null;
    /** Rename mode with an Account List: the declaration a new target of each unmapped account would get. */
    readonly listTypes: Readonly<Record<string, QbListType>>;
    /** The source, in the stage `format` vocabulary (`quickbooks-journal`, `qif` …). */
    readonly source: string;
    /** The source name a person reads (`QuickBooks`, `QIF`). */
    readonly sourceLabel: string;
    readonly transactionCount: number;
    readonly postingCount: number;
    readonly dateFormat: QbDateFormat;
    /** Distinct source account names (QuickBooks accounts, QIF accounts and categories) no plain alias in the journal maps yet. Non-empty blocks a commit. */
    readonly unmappedAccounts: readonly string[];
    /** A suggested journal account per unmapped source account, derived from the export; the mapping step pre-fills these for review. */
    readonly suggestedAccounts: Readonly<Record<string, string>>;
    readonly sample: readonly QbSample[];
    /** Null while any account is unmapped — nothing can be built (and so nothing classified) without one. */
    readonly idMatches: QbIdMatches | null;
    /** How many entries a review would cover; null while any account is unmapped. `QbEntries` lists them. */
    readonly review: QbReviewCounts | null;
    /** How many records of the file can't be read, and so are left out. */
    readonly problemCount: number;
    /** The first of them, in file order. */
    readonly problems: readonly QbProblem[];
    /** What the export says is reconciled, an account at a time. */
    readonly reconciled: readonly QbReconciled[];
    /** Marks the import doesn't keep, in words. */
    readonly reconciledNotes: readonly string[];
    /** Every name an entry uses, a parent before what is under it. Empty from an engine that predates it. */
    readonly sources: readonly BookSource[];
    /** Whether everything in the file's own lines would be in the journal, or null for a source whose lines aren't counted. */
    readonly arrival: Arrival | null;
    /** What the entries imported before are missing of this file. Null while a name has no account. */
    readonly fill: BookFill | null;
    /** How many of the new entries look like ones the journal has from somewhere else. */
    readonly similar: number;
    /** Why an import would be refused as things are, such as a balance in the journal it would make wrong. Null when it wouldn't be. */
    readonly refused: string | null;
}

/** What a name in a whole-book export is, as the engine tells them apart. */
export type SourceKind =
    | "bank"
    | "cash"
    | "credit-card"
    | "other-asset"
    | "other-liability"
    | "investment"
    | "tracked"
    | "income"
    | "expense"
    | "equity"
    | "opening-balance"
    | "adjustment"
    | "transfers"
    | "no-category";

/** One name in a whole-book export: an account, a category, or the other side of a transfer. */
export interface BookSource {
    readonly name: string;
    /** Null for a source that says nothing about its accounts, such as QuickBooks. */
    readonly role: "account" | "transfer-target" | "category" | "derived" | null;
    readonly kind: SourceKind | null;
    /** What the file holds, what to ask about, or the rest. */
    readonly group: "accounts" | "check" | "sure";
    readonly check: {readonly reason: string; readonly message: string} | null;
    readonly description: string | null;
    readonly entries: number;
    readonly firstDate: string;
    readonly lastDate: string;
    /** A plain number, or null when it is too large to add up. */
    readonly total: string | null;
    readonly account: string | null;
    /** What says it is `account`; null when that is only a suggestion. */
    readonly answeredBy: string | null;
    /** The balance the file itself gives it, from its last statement. */
    readonly statement: {readonly date: string; readonly balance: string} | null;
}

/** One entry that uses a name, to tell what the name is for. */
export interface SourceExample {
    readonly date: string;
    readonly payee: string;
    readonly memo: string | null;
    readonly number: string | null;
    readonly amount: string | null;
    /** The other names in the entry, as the file has them. */
    readonly others: readonly string[];
}

/** An account the export has reconciled entries in. */
export interface QbReconciled {
    readonly account: string;
    /** What the export calls it. */
    readonly sources: readonly string[];
    /** The date of its last reconciled entry. */
    readonly through: string | null;
    /** What is reconciled by then, added up, as the journal writes amounts. */
    readonly balance: string | null;
    /** All of what the import does about it, in words. */
    readonly message: string;
}

/** What an {@link ArrivalMissing} is. */
export type ArrivalPart = "transaction" | "note" | "check-number" | "class" | "line";

/** Something in the file's own lines that isn't in the journal. */
export interface ArrivalMissing {
    readonly part: ArrivalPart;
    /** 1-based, in the file. */
    readonly line: number;
    readonly text: string;
    /** The record's date and payee as the file has them. */
    readonly date: string;
    readonly payee: string;
    /** Its entry was in the journal before this import, which leaves it alone. */
    readonly earlier: boolean;
}

/** One kind of thing, counted. `inFile` is the sum of the others. */
export interface ArrivalTally {
    readonly inFile: number;
    readonly inBooks: number;
    /** The other half of a transfer that another record has already. */
    readonly joined: number;
    /** In a record left out because the journal had an entry of its own for it. */
    readonly matched: number;
    /** In a record that is left out because it can't be read. */
    readonly skipped: number;
    readonly missing: number;
}

/** Why a record, or an entry of the journal's, makes a balance another one. */
export type ArrivalWhy = "twice" | "one-sided" | "category" | "left-out" | "lost" | "again" | "other" | "outside" | "unsure";

/** One account's own records in the file, added up, and what the journal has in it for the same days. */
export interface ArrivalSum {
    /** What the file calls it: several when they became one. */
    readonly names: readonly string[];
    readonly account: string;
    readonly inFile: string;
    readonly inBooks: string;
    /** How much more the journal has. Null when they are the same. */
    readonly difference: string | null;
    /** All of it is of the user's doing: what they changed, or left out. */
    readonly isKnown: boolean;
    /**
     * What makes the difference, and what can be another amount (`unsure`), which can be
     * there without one. `line` is null for an entry of the journal's.
     */
    readonly records: readonly {
        readonly line: number | null;
        readonly date: string;
        readonly payee: string;
        readonly amount: string;
        readonly why: ArrivalWhy;
    }[];
    readonly recordsTotal: number;
    /** The file has where the account starts, so `inFile` is its balance in the app the file is from. */
    readonly fromStart: boolean;
    /** How much, and why. */
    readonly message: string;
}

/** What the file's own lines hold, compared with the journal. */
export interface Arrival {
    readonly transactions: ArrivalTally;
    readonly notes: ArrivalTally;
    readonly checkNumbers: ArrivalTally;
    readonly classes: ArrivalTally;
    /** The first of them, in file order. */
    readonly missing: readonly ArrivalMissing[];
    readonly missingTotal: number;
    /** How many of those are in entries the journal had before this import. */
    readonly missingEarlier: number;
    /** Lines nothing uses, and why. */
    readonly leftOut: readonly {readonly section: string; readonly code: string; readonly lines: readonly number[]; readonly reason: string}[];
    /** Each account of the file whose records are counted. Null when the user's answers have changed what they come to. */
    readonly balances: readonly ArrivalSum[] | null;
}

/** An account's balance once the import is in the journal, to compare with the app it came from. */
export interface BookBalance {
    /** What the export calls it: several when they became one account. */
    readonly names: readonly string[];
    readonly account: string;
    readonly balance: string;
    /** It holds shares too: `balance` is its cash. */
    readonly cashOnly: boolean;
}

/** How many entries each kind of review covers. */
export interface QbReviewCounts {
    readonly all: number;
    /** Those whose category is unknown. */
    readonly unknown: number;
}

/** `POST /api/import/qb-journal/{stageId}/entries`: one page of the entries an import would write. */
export interface QbEntries {
    /** How many there are on every page together. */
    readonly total: number;
    readonly entries: readonly StagedTxn[];
}

/** One record of a whole-book export that can't be read. */
export interface QbProblem {
    /** Names it in a fix, and stays the same when the file is read again. */
    readonly id: string;
    /** 1-based, in the file. */
    readonly line: number;
    readonly account: string | null;
    /** The record as the file has it, a field per line. */
    readonly text: string;
    /** What is wrong, as a phrase: `no date`. */
    readonly reason: string;
    /** What a fix has to say, or null when only the file can be corrected. */
    readonly fix: "date" | "amount" | null;
    /** What the account's balance is without, when the record says. */
    readonly amount: string | null;
    /** The source says it is reconciled. */
    readonly reconciled: boolean;
}

/** What a record that can't be read should have said. */
export interface BookFix {
    readonly id: string;
    /** `YYYY-MM-DD`. */
    readonly date?: string;
    /** A plain number. */
    readonly amount?: string;
}

/** One `include`d file a commit touched, and whether it is still in date order after the write. */
export interface QbFileOrdering {
    /** A relative handle usable directly with the existing `POST /api/import/sort` route. */
    readonly journalId: string;
    readonly inOrder: boolean;
    readonly moves: readonly SortMove[];
}

/** Whether the journal is still in date order after the import, per touched file (a multi-year import can touch more than one). */
export interface QbOrdering {
    readonly inOrder: boolean;
    readonly files: readonly QbFileOrdering[];
    /** Transactions the `autoSortJournal` preference's re-sort already moved, across every touched file. */
    readonly sorted: number;
}

/** `POST /api/import/qb-journal/commit` — what was written. */
export interface QbCommitResult {
    readonly imported: number;
    /** Conflicting transactions replaced with the export's version; 0 unless the commit named some (`updateIds`) or all (`updateChanged`). */
    readonly updated: number;
    /** Which ids were replaced, in export order. */
    readonly updatedIds: readonly string[];
    readonly idMatches: QbIdMatches;
    readonly ordering: QbOrdering;
    /** How many records of the file can't be read, and so are left out. */
    readonly problemCount: number;
    /** The first of them, in file order. */
    readonly problems: readonly QbProblem[];
    /** What the export says is reconciled, an account at a time. */
    readonly reconciled: readonly QbReconciled[];
    /** Marks the import didn't keep, in words. */
    readonly reconciledNotes: readonly string[];
    /** Whether everything in the file's own lines is in the journal as saved, or null for a source whose lines aren't counted. */
    readonly arrival: Arrival | null;
    /** Why `arrival` couldn't be worked out, though the import was written. */
    readonly arrivalFailed: string | null;
    /** The accounts the export holds, with their balances now. */
    readonly balances: readonly BookBalance[];
    /** Review overrides applied to the written transactions. */
    readonly overrides: number;
    /** Existing journal transactions edited in the same write. */
    readonly journalEdited: number;
    /** What was filled in, or null when that wasn't asked for. */
    readonly filled: BookFill | null;
    /** How many new entries weren't added, because the journal had them from somewhere else. */
    readonly same: number;
    /** Each of those, beside the journal's own. */
    readonly leftOut: readonly SimilarEntry[];
}
