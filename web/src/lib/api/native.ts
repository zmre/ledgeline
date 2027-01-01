// ledgeline-engine native (/api/*) HTTP client. Fetch + query-string building +
// error taxonomy only; wire-shape knowledge lives in nativeDecode.ts. Mirrors
// HledgerApi (the wire client) but distinguishes a server that is not the
// Ledgeline engine (no native routes) from one that is unreachable. The SPA
// requires the native API; there is no plain-hledger-web fallback.

import type {RenameRequest, SaveAccountsBody, SaveManyBody} from "#ui/accounts/types.js";
import type {DiscoverInput as AiDiscoverInput, ProfileInput as AiProfileInput} from "#ui/assistant/types.js";
import type {WireAutoRuleFormIn} from "#lib/autoRules/ruleForm.js";
import type {SaveAutoRuleBody} from "#lib/autoRules/types.js";
import type {BudgetPeriod} from "#lib/budget/types.js";
import type {FilterPlace} from "#lib/filters/types.js";
import type {ChartGroupBy} from "#lib/journalView/types.js";
import type {CreateLedgerBody} from "#lib/onboarding/types.js";
import type {SaveHledgerConfBody} from "#lib/settings/hledgerConfTypes.js";
import type {PinnableUiPrefKey} from "#lib/settings/uiPrefs.js";
import {today as localToday} from "#lib/reports/periods.js";
import {decodeProblem} from "#lib/sync/decode.js";
import type {
    SourceFileKind,
    WireAccountPatch,
    WireDismiss,
    WireLinkRequest,
    WireManualUpdate,
    WireProblem,
    WireSourceApprove,
    WireSourceUseIds,
    WireSourceCreate,
    WireSourcePatch,
} from "#lib/sync/types.js";
import {servedFile, type ServedFile} from "#ui/export/download.js";
import {ConflictError, NativeApiUnavailableError, NotFoundError, ValidationError} from "#ui/api/client.js";
import {ApiUnreachableError, authHeaders, REQUEST_TIMEOUT_MS, withDeadline} from "./client";

/** The configured server answered, but has no /api/* routes (it is not the
 * Ledgeline engine, or predates the route). The class is the shared one in
 * `#ui/api/client`, so `AsyncSection` (packages/ui) recognises it. */
export {NativeApiUnavailableError};

/** User-facing copy for the missing-engine case (a 404 or non-JSON on /api/*). */
export const NATIVE_UNAVAILABLE_MESSAGE = "This server doesn't provide Ledgeline's report API — start the Ledgeline engine.";

/**
 * 400 on a READ — the engine answered and REFUSED to compute the report,
 * naming a journal-authoring mistake (an unknown `holdings:` or `issection:`
 * tag value, and their relatives). The read path's counterpart of the write
 * path's [`ValidationError`]: the message is the server's own sentence, and
 * the remedy is editing the journal — never the connection, which is why this
 * is deliberately NOT an [`ApiUnreachableError`] subclass. Before it existed,
 * every consumer that branches on class read a journal typo as network
 * trouble (editFailure.ts mapped it to kind "network").
 */
export class EngineRefusalError extends Error {
    constructor(message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "EngineRefusalError";
    }
}

/** The response header naming an error's kind beside its plain-text sentence (the engine's `ERROR_KIND_HEADER`). */
const ERROR_KIND_HEADER = "x-ledgeline-error";

/**
 * 400 for a view whose Commodities choice can't be shown: a Show in that
 * nothing on it converts into, which the engine marks with
 * `x-ledgeline-error: unconvertible`. A refusal like any other
 * [`EngineRefusalError`], but its remedy is another choice, not the journal:
 * the view keeps its Commodities control usable, with this sentence in it,
 * so the user can switch back (`choiceOffer` in commodityChoice.ts).
 */
export class CommodityChoiceError extends EngineRefusalError {
    constructor(message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "CommodityChoiceError";
    }
}

/**
 * 400 for a report filter the engine can't read or won't use here (`date:`,
 * an open quote), which it marks with `x-ledgeline-error: filter`. Its remedy
 * is the filter field, so the page says so there instead of in the report.
 */
export class FilterError extends EngineRefusalError {
    constructor(message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "FilterError";
    }
}

/** The refusal a 400's kind header names, or null for one without a kind this page treats differently. */
function namedRefusal(response: Response, message: string): EngineRefusalError | null {
    switch (response.headers.get(ERROR_KIND_HEADER)) {
        case "unconvertible":
            return new CommodityChoiceError(message);
        case "filter":
            return new FilterError(message);
        default:
            return null;
    }
}

/**
 * A 5xx the engine answered WITH a sentence: it was reachable, it tried, and
 * something on its side failed ("Internal error: …", "the import was undone
 * because …"). Deliberately NOT an [`ApiUnreachableError`]: the connection is
 * fine, so "check the connection" (editFailure's "network" kind, the setup
 * modal's launch-command hint) is the wrong advice. A 5xx with no usable body
 * — an empty one, a proxy's HTML page — still is one.
 */
export class EngineError extends Error {
    readonly status: number;

    constructor(message: string, status: number, options?: ErrorOptions) {
        super(message, options);
        this.name = "EngineError";
        this.status = status;
    }
}

/**
 * The error for a non-OK answer the caller has no mapping for: an
 * [`EngineError`] for a 5xx carrying the engine's own sentence, else an
 * [`ApiUnreachableError`] with `message` or the status line.
 */
function unmappedFailure(status: number, message: string, statusLine: string): Error {
    if (status >= 500 && message !== "") return new EngineError(message, status);
    return new ApiUnreachableError(message || statusLine);
}

// The write-path (edit) error taxonomy: 409 `ConflictError`, 400
// `ValidationError`, 404 `NotFoundError`. The classes are the shared ones in
// `#ui/api/client`, so the assistant (`#ui/assistant`) recognises them.
export {ConflictError, NotFoundError, ValidationError};

/**
 * 422 on an import's commit: it changes an entry on a statement a person
 * reconciled, and the message says which. Nothing was written; the same body
 * with `intoReconciled` writes it.
 */
export class IntoReconciledError extends Error {
    constructor(message: string, options?: ErrorOptions) {
        super(message, options);
        this.name = "IntoReconciledError";
    }
}

/**
 * Bank sync: the engine REFUSED, and said why in a structured
 * `WireProblem` (HTTP 422 `{problem}`), so the wizard can show the plan's
 * wording and its one action — "This token was already used…" with Open
 * SimpleFIN — rather than a bare status line.
 */
export class SyncProblemError extends Error {
    readonly problem: WireProblem;
    constructor(problem: WireProblem, options?: ErrorOptions) {
        super(problem.message, options);
        this.name = "SyncProblemError";
        this.problem = problem;
    }
}

/** A 422 body as a `SyncProblemError`; a body that is not `{problem}` still says something. */
function syncProblemFrom(message: string, raw: string): Error {
    try {
        const body = JSON.parse(raw) as {problem?: unknown};
        return new SyncProblemError(decodeProblem(body.problem, "sync 422 problem"));
    } catch (cause) {
        return new ValidationError(message || "Bank sync refused the request.", {cause});
    }
}

// ---------------------------------------------------------------------------
// Write-path wire types (native, camelCase). `Dec` is string-mantissa encoded
// exactly like the report endpoints (see nativeDecode.ts) so a large computed
// value never loses precision through a JS number.
// ---------------------------------------------------------------------------

/** An exact decimal on the wire: value = mantissa / 10^places (string mantissa). */
export interface WireDec {
    mantissa: string;
    places: number;
}

export type WireStatus = "cleared" | "pending" | "unmarked";
export type WireCostKind = "unit" | "total";
export type InsertPosition = "append" | "dateOrdered";

/** A `@`/`@@` cost annotation on a posting amount. */
export interface WireCost {
    kind: WireCostKind;
    amount: {commodity: string; quantity: WireDec};
}

/** A single-commodity posting amount, optionally priced with a cost. */
export interface WirePostingAmount {
    commodity: string;
    quantity: WireDec;
    cost?: WireCost;
    /**
     * The amount's lot, every part optional (`{}` has none).
     * Read only with the body's `lotsAsSent`: the engine keeps a lot the file
     * already writes exactly as written and writes any other in the least
     * syntax that holds it.
     */
    lot?: WireLot;
}

/** A lot annotation on the write wire. `cost.kind` "total" is a `{{TOTAL}}`. */
export interface WireLot {
    date?: string;
    label?: string;
    cost?: WireCost;
}

/** Real / unbalanced-virtual `(a)` / balanced-virtual `[a]` on the write wire. */
export type WirePostingType = "regular" | "virtual" | "balancedVirtual";

/** A `=`/`==`/`=*`/`==*` balance assertion: `total` is `==`, `inclusive` is `=*`. */
export interface WireBalanceAssertion {
    amount: {commodity: string; quantity: WireDec};
    inclusive: boolean;
    total: boolean;
}

/**
 * One posting: an account and an OPTIONAL amount — no `amount` marks the elided/inferred leg.
 *
 * `type` and `balanceAssertion` are optional, but omitting them means the
 * posting HAS neither — the engine writes exactly what it is sent. A
 * read-modify-write (the edit popup's PUT) must therefore echo both back or it
 * destroys them, which is what DL-2 was.
 */
export interface WirePostingInput {
    account: string;
    status?: WireStatus;
    comment?: string;
    amount?: WirePostingAmount;
    type?: WirePostingType;
    balanceAssertion?: WireBalanceAssertion;
}

/** `POST /api/transactions` (ADD) / `PUT /api/transactions/{index}` (REPLACE) request body. */
export interface AddTransactionBody {
    date: string;
    date2?: string;
    status?: WireStatus;
    code?: string;
    description?: string;
    comment?: string;
    position?: InsertPosition;
    postings: WirePostingInput[];
    /**
     * Every amount states its lot: one without `lot` has none,
     * and a lot the user removed stays removed. Without it the engine ignores
     * the body's lots and puts back each lot the file writes.
     */
    lotsAsSent?: boolean;
}

/** REPLACE uses the identical whole-transaction body shape as ADD. */
export type ReplaceTransactionBody = AddTransactionBody;

// ---------------------------------------------------------------------------
// Accrual recognition request bodies. Amounts in a schedule line are
// decimal TEXT (`"-12000.00"`), signed as the source posting writes them.
// ---------------------------------------------------------------------------

/** `POST /api/recognition/post`. */
export interface RecognitionPostBody {
    generation: string;
    /** Post entries dated on or before this (never after today); today when absent. */
    through?: string;
    /** Only these; every open due entry when absent. */
    entries?: {id: string; recognized: string}[];
    /** Fold the closed periods' entries into one adjustment per schedule, dated today. */
    includeClosed?: boolean;
    today?: string;
}

/** A schedule's inputs on the way in. `id` absent: the engine draws one. */
export interface WireScheduleSpecIn {
    id?: string;
    lines: {sourceAccount: string; targetAccount: string; commodity: string; quantity: string; party?: {kind: "customer" | "vendor"; name: string}}[];
    start: string;
    term: {months: number} | {through: string};
    proration?: "anniversary" | "calendar";
    description: string;
    headerTags?: [string, string][];
}

/** `POST /api/recognition/preview` and `/save`. */
export interface RecognitionSaveBody {
    source?: {kind: "add"; transaction: AddTransactionBody} | {kind: "replace"; index: number; fingerprint: string; transaction: AddTransactionBody};
    schedules: WireScheduleSpecIn[];
    createFile?: boolean;
    /** The preview's `accrualGeneration`: refuse if the books changed since. */
    accrualGeneration?: string;
    today?: string;
}

/** `GET /api/settlements` query. `tolerance` is basis points of the invoice. */
export interface SettlementsQuery {
    today: string;
    lookback?: number;
    tolerance?: number;
    /** Days a payment may precede its invoice. */
    lead?: number;
}

/** One side of a link, as listed (its fingerprint is checked). */
export interface WireSettleSideIn {
    index: number;
    posting: number;
    fingerprint: string;
}

/** `POST /api/settlements/link`. */
export interface SettlementLinkBody {
    invoice: WireSettleSideIn;
    payment: WireSettleSideIn;
    /** Required for a short payment with no fee history. */
    feeAccount?: string;
    tolerance?: number;
}

/** `POST /api/settlements/link-all`. */
export interface SettlementLinkAllBody {
    generation: string;
    lookback?: number;
    tolerance?: number;
    lead?: number;
    today?: string;
}

/** One surgical posting edit for PATCH: `index` is the 0-based posting position within the transaction. */
export interface PatchPostingEdit {
    index: number;
    account: string;
}

/** `PATCH /api/transactions/{index}` (SURGICAL) body — send only the field(s) that changed. */
export interface PatchTransactionBody {
    description?: string;
    status?: WireStatus;
    postings?: PatchPostingEdit[];
}

/** The transaction as it landed in the journal after the reparse (native response shape). */
export interface WireTransaction {
    index: number;
    date: string;
    date2?: string;
    status: WireStatus;
    code: string;
    description: string;
    postings: {account: string; amounts: WirePostingAmount[]; status: string; type: string; balanceAssertion?: WireBalanceAssertion}[];
}

/** 201 (ADD) / 200 (REPLACE, PATCH) response: the resulting transaction + its (re)assigned index. */
export interface MutationResult {
    index: number;
    transaction: WireTransaction;
}

/** `DELETE /api/transactions/{index}` 200 response. */
export interface DeleteResult {
    deletedIndex: number;
    remaining: number;
}

// ---------------------------------------------------------------------------
// Transaction review: `POST /api/transactions/batch`.
// ---------------------------------------------------------------------------

/**
 * One edit to one transaction, tagged by `op`. Every op but `replace` is
 * SURGICAL: it rewrites only the text it names, so an elided amount stays
 * elided. `replace` re-renders the whole transaction from a PUT-shaped body
 * and must be the entry's first op; ops after it apply to the re-rendered text.
 *
 * `setPostingAccount.posting` counts the postings the FILE writes (the form's
 * rows, `txnToForm`'s), not the served ones — a posting an `=` rule generated
 * cannot be addressed. (`PATCH`'s `postings[].index` counts served postings;
 * the two differ only with `--auto` in force.)
 */
export type WireEditOp =
    | {op: "setDescription"; description: string}
    | {op: "setPostingAccount"; posting: number; account: string}
    /** `value: null` removes every occurrence of the tag. */
    | {op: "setTxnTag"; name: string; value: string | null}
    /**
     * The whole transaction comment's FREE TEXT, one line per `\n`: the
     * header's same-line comment and the `;` lines above the first posting.
     * Each tag stays on the line it is on (`commentFreeText` reads it back).
     */
    | {op: "setTxnComment"; comment: string}
    /** The primary date, `YYYY-MM-DD`. */
    | {op: "setDate"; date: string}
    /** The secondary date, `YYYY-MM-DD`; `null` removes it. */
    | {op: "setDate2"; date2: string | null}
    | {op: "setStatus"; status: WireStatus}
    /** The `(CODE)`; `null` removes it. No `)` or `;`, no surrounding spaces. */
    | {op: "setCode"; code: string | null}
    /**
     * A written posting's WHOLE comment, verbatim (tags included): line 0 on
     * the posting's line (empty: none), each later line one `;` line under
     * it. `null` removes it.
     */
    | {op: "setPostingComment"; posting: number; comment: string | null}
    /** Drop a written posting's balance assertion, keeping its amount or its elision. */
    | {op: "removePostingAssertion"; posting: number}
    /**
     * One tag on a written posting's own comment: set it to exactly
     * one value, or (`value: null`) remove every occurrence. Nothing else in
     * the comment moves.
     */
    | {op: "setPostingTag"; posting: number; name: string; value: string | null}
    /** Add one value of a repeatable posting tag (`nomatch:a, nomatch:b`); a no-op when it is there. */
    | {op: "addPostingTagValue"; posting: number; name: string; value: string}
    /** Remove that one value of a posting tag, leaving its other values; a no-op when it is absent. */
    | {op: "removePostingTagValue"; posting: number; name: string; value: string}
    | {op: "replace"; transaction: ReplaceTransactionBody};

/** One transaction's edits, with the fingerprint of the text the client was shown. */
export interface WireBatchEdit {
    index: number;
    fingerprint: string;
    ops: WireEditOp[];
}

/** `POST /api/transactions/batch` body: every edit applied as one, all or nothing. */
export interface BatchTransactionsBody {
    edits: WireBatchEdit[];
}

// ---------------------------------------------------------------------------
// Transfer matching: `/api/matches`.
// ---------------------------------------------------------------------------

/** `GET /api/matches` settings. */
export interface MatchesQuery {
    today: string;
    /** Days two halves may be apart: 1–60, default 10. */
    window?: number;
    /** Only postings this many days back are proposed: 0 (no limit)–36500, default 365. */
    lookback?: number;
    /**
     * The import entry point: only pairs with a half among the last
     * COUNT transactions of the journal file JOURNAL_ID, spelled
     * `JOURNAL_ID:COUNT` — an import commit's `${journalWritten}:${imported}`.
     */
    since?: string;
}

/**
 * One posting a match write names: the transaction's index, the posting's
 * position among the postings the FILE writes (a proposal half's `posting`),
 * the fingerprint it was served with, and optionally a new description for
 * that transaction, saved in the same write ("Link and Save").
 */
export interface WireMatchHalf {
    index: number;
    posting: number;
    fingerprint: string;
    description?: string;
}

/** `POST /api/matches/link` and `/reject`. */
export interface MatchPairBody {
    a: WireMatchHalf;
    b: WireMatchHalf;
}

/**
 * `POST /api/matches/link` for a group: 2–256 postings on one
 * clearing account, in different transactions, summing to exactly zero —
 * a suggested combination's `a` plus its `group`, or a hand-picked set.
 */
export interface MatchGroupBody {
    members: WireMatchHalf[];
}

/** `GET /api/matches/for/{index}` settings. */
export interface TransactionMatchesQuery {
    today: string;
    /** Days either side for `nearby` and the combinations: 1–60, default 10. */
    window?: number;
}

/** `POST /api/matches/unlink`: the id, and the postings the client saw carrying it (1–16). */
export interface UnlinkMatchBody {
    matchId: string;
    halves: WireMatchHalf[];
}

/** `POST /api/matches/forget`: the `nomatch` value, and the postings the client saw carrying it (1–16). */
export interface ForgetRejectionBody {
    value: string;
    halves: WireMatchHalf[];
}

/** `POST /api/matches/link-all`: pairs only (never a combination), no posting in two. */
export interface LinkAllMatchesBody {
    pairs: MatchPairBody[];
}

/** The review queues' shared settings: the client's date, Recents' cap and the lookback window. */
export interface ReviewWindowQuery {
    today: string;
    limit?: number;
    /** 0 = no limit. */
    maxDays?: number;
}

// ---------------------------------------------------------------------------
// CSV import rules write path (`PUT /api/rules/{*id}`).
//
// The body is the COMPLETE intended shape of the document, and the engine
// refuses a plan that does not account for every item it handed out — so an
// omitted item is a 400, never a silent truncation. No variant carries raw text:
// a client can only name typed content the engine's own renderers produce, or
// name an id whose bytes were already read from that file. That is why `trivia`,
// `include`, `opaque` and the `source`/`archive` directives have no variant here
// at all — `keep` is the only form the engine accepts for them.
// ---------------------------------------------------------------------------

/** Emit an existing item's bytes unchanged. Moving one is just listing it somewhere else. */
export interface KeepRulesItem {
    kind: "keep";
    id: number;
}

/** `id` present ⇒ rewrite that item in place; absent ⇒ insert a new one. */
export interface DirectiveRulesItem {
    kind: "directive";
    id?: number;
    name: string;
    value: string;
}

export interface FieldsRulesItem {
    kind: "fields";
    id?: number;
    names: string[];
}

export interface AssignmentRulesItem {
    kind: "assignment";
    id?: number;
    field: string;
    value: string;
}

/** A matcher on the write wire: an absent `field` is a whole-record match. */
export interface RulesMatcherInput {
    field?: string;
    pattern: string;
}

/**
 * One OR-branch on the write wire: its matchers are AND-ed.
 *
 * A client says "these matchers are AND-ed" by NESTING them and never by
 * writing a combinator — the engine still refuses a pattern that starts with
 * `&` or `!`, so there is no text path from here to one.
 */
export interface RulesMatcherGroupInput {
    matchers: RulesMatcherInput[];
}

export interface IfBlockRulesItem {
    kind: "ifBlock";
    id?: number;
    groups: RulesMatcherGroupInput[];
    assignments: {field: string; value: string}[];
    /**
     * hledger's `skip`/`end`, OMITTED when the rule only sets fields.
     *
     * Omitted rather than `null` for the same reason `id` is: the body is
     * `deny_unknown_fields` server-side and the engine reads an absent key as
     * "no control word". There is deliberately no way to ask for `skip N` from
     * here — that skips N records rather than the matched one, and the engine
     * does not model it.
     */
    control?: "skip" | "end";
}

export type SaveRulesItem = KeepRulesItem | DirectiveRulesItem | FieldsRulesItem | AssignmentRulesItem | IfBlockRulesItem;

/** `PUT /api/rules/{*id}` body. `deny_unknown_fields` server-side: a typo'd key is a 400, not a no-op. */
export interface SaveRulesBody {
    /** The revision the document was read with. A mismatch is a 409 and nothing is written. */
    revision: string;
    items: SaveRulesItem[];
    /** Items dropped on purpose. Omitting an item is NEVER an implicit delete. */
    delete: number[];
}

/**
 * `POST /api/rules-create` — draft a rules file for a staged upload.
 *
 * Note what is NOT here: no column mapping and no date format. The draft is the
 * engine's own reading of the data, and the user corrects it by editing the
 * returned document and saving THAT, through the ordinary `PUT` and the
 * ordinary typed item vocabulary. Sending overrides here would be a second way
 * to say the same thing, and the two would drift.
 *
 * This route writes nothing. `saveRules(id, createRulesBody(...))` does.
 */
export interface CreateRulesBody {
    /** The SAME handle the candidate list already has — the file is already staged. */
    stageId: string;
    /** The id the new file will have, exactly as every other rules route takes one. */
    id: string;
    /** The account this statement IS. May be empty; the form fills it in. */
    account1: string;
}

/**
 * Percent-encode a rules id for a URL path, SEGMENT BY SEGMENT.
 *
 * The route is a greedy `{*id}` wildcard and a real id contains slashes
 * (`import/2026/bank.csv.rules`), so the separators must survive as separators —
 * `encodeURIComponent` over the whole string would turn them into `%2F` and the
 * server would resolve a name no scan ever produced. Encoding each component
 * still escapes a space or a `#` inside one file name, which the id may contain.
 */
function encodeRulesId(id: string): string {
    return id.split("/").map(encodeURIComponent).join("/");
}

// ---------------------------------------------------------------------------
// New Transactions import flow (`/api/import/*`, `/api/prefs`).
//
// `stage` is the SPA's first upload: raw bytes, not JSON. Everything else on
// this route family is an ordinary JSON mutation and goes through `mutate`.
// ---------------------------------------------------------------------------

/**
 * The engine's `MAX_UPLOAD_BYTES`, enforced by a `DefaultBodyLimit` on the stage
 * route alone.
 *
 * Duplicated here on purpose: refusing a 40 MiB workbook before spending a
 * minute uploading it is worth one constant, and the server still enforces it —
 * this is a courtesy, never the check.
 */
export const MAX_UPLOAD_BYTES = 16 * 1024 * 1024;
/** The largest file the assistant takes as an attachment (the engine's own cap). */
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

/**
 * The dry-run request body, and the base of the commit body.
 *
 * **`rulesId` and `journalId` are NOT nullable.** The Save-CSV-only path — no
 * rules file fits, keep the converted CSV anyway — is `ImportSaveCsvBody` on its
 * own route, because a dry-run with no rules file has nothing to propose and
 * nothing to reconcile. Nullable handles here would encode a request the engine
 * cannot answer and put a null check in front of every use of either field; the
 * engine's `WireDryRunRequest` says the same in Rust.
 *
 * `balance`/`balanceAccount` are decimal TEXT and an account name — never
 * numbers (convention #1).
 */
export interface ImportRunBody {
    stageId: string;
    rulesId: string;
    csvPath: string;
    journalId: string;
    balance: string | null;
    balanceAccount: string | null;
    /** The day `balance` is of. Omitted, the engine uses the file's own. */
    balanceDate?: string;
    /**
     * Review edits to staged transactions, applied by the engine
     * to the regenerated entries before they are shown or appended. Omitted
     * when there are none, so a body without review edits is byte-for-byte the
     * one an older client sent.
     */
    overrides?: WireStagedOverride[];
}

/**
 * One review edit to a STAGED CSV transaction: the 0-based
 * position in the dry run's `entries`, the fingerprint of the GENERATED text
 * it was made on, and the batch route's ops. A fingerprint the regenerated
 * transaction no longer has is a 409 naming the ordinal.
 */
export interface WireStagedOverride {
    ordinal: number;
    fingerprint: string;
    ops: WireEditOp[];
}

/** The QuickBooks twin of {@link WireStagedOverride}, keyed by Trans #. */
export interface WireQbOverride {
    id: string;
    fingerprint: string;
    ops: WireEditOp[];
}

/** `POST /api/import/commit` — the dry-run body plus whether to write the balance assertion. */
export interface ImportCommitBody extends ImportRunBody {
    writeAssertion: boolean;
    /** Change entries on a statement that is already reconciled. Without it the engine asks first ({@link IntoReconciledError}). */
    intoReconciled?: boolean;
    /**
     * Edits to similar EXISTING journal transactions, applied under the
     * same lock and in the same write as the append. Omitted when none.
     */
    journalEdits?: WireBatchEdit[];
    /** Add what the entries held already are missing of the statement, in the same write. Omitted means off. */
    fillDetails?: boolean;
}

/** `POST /api/import/rule-preview` — the dry run's four handles plus the candidate rule. */
export interface ImportRulePreviewBody {
    stageId: string;
    rulesId: string;
    csvPath: string;
    journalId: string;
    rule: WireRuleSpec;
}

/** `POST /api/review/rule-preview` — a journal card's transaction, the rules file picked for it, and the candidate rule. */
export interface ReviewRulePreviewBody {
    index: number;
    rulesId: string;
    rule: WireRuleSpec;
}

/** A candidate `if` block. A matcher with no `field` matches the whole CSV record. */
export interface WireRuleSpec {
    matchers: {field?: string | null; pattern: string}[];
    assignments: {field: string; value: string}[];
}

/**
 * `POST /api/import/save-csv` — keep the converted CSV, import nothing.
 *
 * Two fields, and that is the whole request: there is no rules file, so there is
 * no journal, no balance and no assertion. The response is
 * `{csvWritten}` and decodes through `decodeCommitResult`, whose absent
 * `journalWritten` already means "no journal was touched".
 */
export interface ImportSaveCsvBody {
    stageId: string;
    csvPath: string;
}

/**
 * One change to one `alias` line, tagged by `kind`.
 *
 * There is no `move`: aliases are POSITIONAL, so reordering them is a semantic
 * change dressed as a cosmetic one, and the engine does not offer it either.
 * `append` carries no position because the end of the file is the only place an
 * alias can be inserted without changing what anything above it means.
 */
export type SaveAliasEdit =
    | {kind: "replace"; index: number; pattern: string; replacement: string; regex: boolean}
    | {kind: "delete"; index: number}
    | {kind: "append"; pattern: string; replacement: string; regex: boolean};

/**
 * `PUT /api/aliases/{*journalId}`.
 *
 * Unlike a rules-file save, omitting a line is NOT a delete: this request cannot
 * reorder and cannot delete by omission, so naming one line changes one line and
 * an empty `edits` writes nothing at all.
 */
export interface SaveAliasesBody {
    revision: string;
    edits: SaveAliasEdit[];
}

// The account editor's save types live with the shared editor.
export type {SaveAccountEdit, SaveAccountsBody, SaveAccountTag, SaveManyBody, RenameRequest} from "#ui/accounts/types.js";

/**
 * One change to one file's budget goals, matching `budget_api::WireChange`.
 *
 * Every `value` is an ENTRY magnitude — what the user typed, never a sign. The
 * engine negates it for an income account on the way in, which is why no caller
 * does. `WireDec` because this is a request body: the wire carries a
 * string-encoded mantissa so a large exact value never loses precision through a
 * JS number, and `encodeDec` is the one conversion.
 *
 * Here rather than in `#lib/budget/types.ts` for the reason `SaveAliasesBody` is
 * here: request bodies are this module's vocabulary, and putting it beside the
 * domain types would make `budget/types.ts` import `WireDec` back out of this
 * file for a cycle that buys nothing.
 */
export type BudgetChange =
    | {kind: "set"; index: number; value: WireDec}
    | {kind: "remove"; index: number}
    | {kind: "move"; index: number; period: BudgetPeriod; value: WireDec}
    | {kind: "add"; block: number; account: string; value: WireDec; commodity?: string}
    | {kind: "addRule"; period: BudgetPeriod; description: string; account: string; value: WireDec; commodity?: string};

/**
 * `PUT /api/budget/lines/{*journalId}` — one change to one file's budget goals.
 *
 * Exactly ONE change per request, unlike a rules or alias save. A change is
 * planned by the engine into however many line rewrites it needs (a goal edit in
 * a balanced rule also moves its counter-leg), so batching two gestures would
 * mean planning each against a file the other has already moved.
 */
export interface SaveBudgetLinesBody {
    revision: string;
    change: BudgetChange;
}

/** `PUT /api/prefs`. `hledgerPath: null` means "unset": discover hledger. */
export interface PrefsBody {
    hledgerPath: string | null;
}

/**
 * `POST /api/import/qb-journal/commit` — just a stage handle.
 *
 * No `journalId`, unlike the CSV commit: this pipeline writes through
 * `JournalEditor::add_transaction` with `InsertPosition::DateOrdered`, which
 * already decides — per transaction, from the journal's own chronology —
 * which `include`d file receives each row, so there is no single destination
 * to name (see `qb_journal_api.rs`'s module docs, "No `journalId`").
 */
export interface QbJournalCommitBody {
    stageId: string;
    /** As on {@link ImportCommitBody}. */
    intoReconciled?: boolean;
    /** What each of the export's names is: every one the preview only suggested, and every one the user changed. */
    mapping?: QbMapping;
    /** Corrections to records the file has wrong. Omitted when none. */
    fixes?: QbFixBody[];
    /** `rename` or `keep`: how accounts are named. Omitted means the journal's default (`QbPreview.defaultMode`). */
    mode?: "rename" | "keep";
    /** Replace transactions the journal already holds differently with the export's version. Omitted means off. */
    updateChanged?: boolean;
    /** Replace only these conflicting ids with the export's version. Never sent with `updateChanged`; omitted means none. */
    updateIds?: string[];
    /** Review edits to staged QuickBooks transactions, by Trans #. Omitted when none. */
    overrides?: WireQbOverride[];
    /** Edits to similar existing journal transactions, in the same write. Omitted when none. */
    journalEdits?: WireBatchEdit[];
    /** Add what the entries held already are missing of the file, in the same write. Omitted means off. */
    fillDetails?: boolean;
    /** Don't add these entries: each is the same as one held already, at `index` as `qbJournalSimilar` listed it. Any other is added. Omitted when none. */
    same?: {id: string; index: number}[];
}

/** What the export's names are. A `kind` alone settles nothing but what is suggested, so only a preview takes one. */
export type QbMapping = Record<string, {account?: string; kind?: string; type?: string}>;

/** What a record that can't be read should have said. */
export interface QbFixBody {
    id: string;
    date?: string;
    amount?: string;
}

/** `POST /api/import/qb-journal/{stageId}/preview` — the preview with the answers so far. */
export interface QbPreviewBody {
    mode?: "rename" | "keep";
    mapping?: QbMapping;
    fixes?: QbFixBody[];
    /** Count every open suggestion as the answer, so the counts are those of importing now. */
    suggested?: boolean;
}

/** `POST /api/import/qb-journal/{stageId}/details` — the entries held already that are missing something, a page at a time. */
export interface QbDetailsBody {
    mode?: "rename" | "keep";
    mapping?: QbMapping;
    fixes?: QbFixBody[];
    /** Those that don't get something, because something else is there, instead of those that do. */
    kept?: boolean;
    offset: number;
    /** At most 1000. */
    limit: number;
}

/** `POST /api/import/qb-journal/{stageId}/entries` — which of the entries an import would write, a page at a time. */
export interface QbEntriesBody {
    mode?: "rename" | "keep";
    mapping?: QbMapping;
    fixes?: QbFixBody[];
    /** Every entry, those whose category is unknown, or those Import adds: not held already, nor probably the same as one that is. */
    show: "all" | "unknown" | "added";
    /** Only these entries, by id. */
    ids?: string[];
    offset: number;
    /** At most 1000. */
    limit: number;
}

/**
 * Longest error body shown to a user; a longer one is cut here with "…". Most
 * of the engine's are single sentences, but an import failure carries the
 * rules engine's message (or the tail of hledger's output, capped by the
 * engine at 15 lines), and that
 * is the half that says what to fix.
 */
export const MAX_ERROR_BODY_CHARS = 2000;

/** The status line `readErrorBody` falls back to. */
function fallbackLine(response: Response, request: string): string {
    return `${request} responded ${response.status} ${response.statusText}`;
}

/**
 * The sentence to report for a failed READ, preferring the engine's own body.
 *
 * The read path used to throw `GET …/api/holdings/other?… responded 400 Bad
 * Request` and drop the body unread, which was fine while every 4xx was a
 * malformed query the SPA itself had built — nobody could act on those, so there
 * was nothing to lose. It stopped being fine when the engine started reporting
 * JOURNAL-authoring mistakes this way: an unknown `holdings:` (or `issection:`)
 * tag value answers `400` with "account 'assets:x' declares `holdings: y`, which
 * is not one of stocks, other, none" — a sentence that names the account, the bad
 * value and the fix, and which the status line replaces with nothing.
 *
 * The write path (`send`) has always preferred the body for the same reason, in
 * its own words. Both paths share `usableErrorBody`'s guards, so neither can
 * drift into showing a proxy's error page.
 */
async function readErrorBody(response: Response, request: string): Promise<string> {
    const fallback = fallbackLine(response, request);
    let body: string;
    try {
        body = await response.text();
    } catch {
        return fallback; // a body that cannot be read is not a message
    }
    const message = usableErrorBody(body);
    return message === "" ? fallback : message;
}

/**
 * The server's own sentence from an error body, or `""` when the body is not a
 * message at all — the caller falls back to its own line (the status line, or
 * a mapped status's friendly sentence).
 *
 * A non-engine server (a proxy, a dev server) answers errors with an HTML
 * DOCUMENT, and a page of markup in an alert box or an edit-failure toast is
 * strictly worse than the status line, so markup is REJECTED. A long plain-text
 * body is the engine's (a parse error with hledger's output under it) and is
 * TRUNCATED to [`MAX_ERROR_BODY_CHARS`]: rejecting it used to replace the one
 * message that said what was wrong with "responded 400".
 */
export function usableErrorBody(body: string): string {
    const trimmed = body.trim();
    if (trimmed === "" || trimmed.startsWith("<")) return "";
    if (trimmed.length <= MAX_ERROR_BODY_CHARS) return trimmed;
    return `${trimmed.slice(0, MAX_ERROR_BODY_CHARS - 1).trimEnd()}…`;
}

type QueryValue = string | number | undefined;

/**
 * Build a `?a=1&b=2` string, dropping undefined and empty-string values (no
 * leading "?" when empty) — except the keys in `keepEmpty`, which are sent even
 * when empty. A commodity is one: `""` is the commodity of bare-number amounts
 * (`2,500.00`), and dropping it made `/api/journal/chart` refuse the request
 * and the running-balance pin fall back to the subtree's default commodity.
 */
export function queryString(values: Record<string, QueryValue>, keepEmpty: readonly string[] = []): string {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(values)) {
        if (value === undefined) continue;
        const text = typeof value === "number" ? String(value) : value;
        if (text !== "" || keepEmpty.includes(key)) params.set(key, text);
    }
    const encoded = params.toString();
    return encoded === "" ? "" : `?${encoded}`;
}

/** The route of one proposal in one assistant session. */
const proposalRoute = (sessionId: string, proposalId: string): string =>
    `/api/ai/sessions/${encodeURIComponent(sessionId)}/proposals/${encodeURIComponent(proposalId)}`;

/** `live=1` when set, nothing otherwise (an absent flag is the engine's default). */
const liveParam = (live: boolean | undefined): string | undefined => (live === true ? "1" : undefined);

/**
 * The Commodities control's params on a holdings route, and the reports'
 * filter. Never `atCost`: a holding's basis is its cost already, and the
 * engine refuses the view.
 */
function holdingsViewParams(query: HoldingsQuery): Record<string, QueryValue> {
    return {...commodityParams({...query, atCost: false}), ...reportFilterParams(query)};
}

/** The window + scope every holdings series route (and the benchmark overlay drawn over one) shares, the Commodities choice included. */
function seriesParams(query: HoldingsSeriesQuery): Record<string, QueryValue> {
    return {
        asOf: query.asOf,
        accounts: query.accounts,
        mode: query.mode,
        interval: query.interval,
        count: query.count,
        since: query.since,
        ...holdingsViewParams(query),
    };
}

/**
 * The benchmark route's name for the holdings filter. NOT `symbols`: that key
 * already names the BENCHMARKS on this route (`symbols=SPY,QQQ`), and the
 * engine reads both off one query string. The wire contract writes
 * `symbols=` for all three stock routes; on this one it cannot mean both.
 */
export const BENCHMARK_HOLDINGS_PARAM = "holdings";

/** The journal filter as the windowed routes take it (the journal filter bar's value). */
export interface JournalQueryFilter {
    from: string | null;
    to: string | null;
    accounts: ReadonlySet<string>;
    query: string;
    /** A report's filter to list inside, applied before `query`: every entry with a posting the report counted. */
    within?: string;
}

/** What every report, holdings and budget route takes besides its own query. */
export interface ReportFilterQuery {
    /** The reports' filter: an hledger query. Absent or blank = the whole books. */
    q?: string;
}

/** `q`, with the local `today` a filter naming a period is read against. Nothing without a filter, so the request is the one it always was. */
export function reportFilterParams({q}: ReportFilterQuery): Record<string, QueryValue> {
    return q === undefined || q.trim() === "" ? {} : {q, today: localToday()};
}

/**
 * A pinned running balance as `/api/journal/rows` takes it:
 * `balance=<account>`, plus `balanceCommodity=` when one was chosen (absent: the
 * engine's default, the commodity with most postings in the subtree).
 */
export interface RunningPinQuery {
    account: string;
    commodity: string | null;
}

/**
 * How the journal shows posted recognition entries, and which
 * months' groups are expanded. The engine ignores both while the accrual
 * helpers are off, and groups nothing under a pinned running balance.
 */
export interface RecognitionRowsQuery {
    mode: "group" | "hide" | "show";
    /** `YYYY-MM` months whose group rows are expanded. */
    expand: readonly string[];
}

/** `recognition=` (omitted for the default `group`) and `expand=` (omitted when empty). */
export function recognitionParams(recognition: RecognitionRowsQuery | null | undefined): Record<string, QueryValue> {
    if (recognition === null || recognition === undefined) return {};
    return {
        recognition: recognition.mode === "group" ? undefined : recognition.mode,
        expand: recognition.expand.length === 0 ? undefined : [...recognition.expand].sort().join(","),
    };
}

/**
 * `from`/`to`/`accounts`/`q`, empty parts dropped; accounts sorted so equal
 * filters build equal URLs. A search also sends the local `today`: a search
 * can be an hledger query, whose relative dates (`date:lastmonth`) the engine
 * reads against it. `within` (a report's filter) is read the same way.
 */
export function filterParams(filter: JournalQueryFilter): Record<string, QueryValue> {
    return {
        from: filter.from ?? undefined,
        to: filter.to ?? undefined,
        accounts: [...filter.accounts].sort().join(","),
        q: filter.query,
        within: filter.within,
        today: filter.query.trim() === "" && filter.within === undefined ? undefined : localToday(),
    };
}

export interface BalanceSheetQuery {
    asOf?: string;
    depth?: number;
}

/**
 * What the Commodities control asks of a report: which commodities to keep,
 * and what to show them in. Taken by the grouped balance sheet, its columns,
 * the grouped income statement, its flows and Accounts.
 *
 * - `value`: `none` is as recorded (the engine's default on these routes),
 *   `market` with no `valueIn` is hledger's `-V`, `cost` the old spelling of
 *   `atCost` with no conversion.
 * - `valueIn`: convert to this commodity (hledger `-X`), which implies market.
 * - `atCost`: amounts with a cost become that cost first (hledger `-B`), then
 *   `valueIn` applies.
 * - `only` / `except`: keep only, or drop, amounts in these commodities,
 *   before any conversion. Never both.
 */
export interface ChosenParams {
    value?: "market" | "cost" | "none";
    valueIn?: string;
    atCost?: boolean;
    only?: readonly string[];
    except?: readonly string[];
}

/** The same for a report that opens in the books' main money. Every other route refuses `main`. */
export interface CommodityParams extends Omit<ChosenParams, "value"> {
    /** `main`: the money the books mostly use, which the answer names (`mainMoney`). */
    value?: ChosenParams["value"] | "main";
}

/**
 * The keys `commodityParams` may send empty, each naming the bare-number
 * commodity `""`: `valueIn=` (show everything in bare numbers) and `only=` /
 * `except=`. Only an absent `valueIn` converts nothing.
 */
const COMMODITY_LIST_KEYS = ["valueIn", "only", "except"] as const;

/**
 * `value`, `valueIn`, `atCost=1`, and the comma lists `only`/`except`, each
 * left out when unset. An empty list is left out too (it narrows nothing),
 * while a list holding only `""` is sent as `only=`, and a `valueIn` of `""`
 * as `valueIn=` — see `queryString`'s `keepEmpty`, which the callers pass
 * `COMMODITY_LIST_KEYS` for.
 */
export function commodityParams(query: CommodityParams): Record<string, QueryValue> {
    const list = (commodities: readonly string[] | undefined): string | undefined =>
        commodities === undefined || commodities.length === 0 ? undefined : commodities.join(",");
    return {
        value: query.value,
        valueIn: query.valueIn,
        atCost: query.atCost === true ? "1" : undefined,
        only: list(query.only),
        except: list(query.except),
    };
}

/**
 * The grouped balance sheet's query. The commodity params come from the
 * Commodities control; with none the engine reads as recorded.
 */
export interface GroupedBalanceSheetQuery extends CommodityParams, ReportFilterQuery {
    asOf?: string;
    /**
     * Account-depth clamp for the rows inside an expanded group. OMIT IT for no
     * clamp — that is the endpoint's contract, and `0` cannot express it because
     * `depth=0` already means hledger's totals-only. The reports page omits it.
     */
    depth?: number;
}
/**
 * The grouped balance sheet at the end of each period across `[from, to]`
 * (`/api/reports/balancesheet/columns`): one column per `interval` bucket,
 * each the sheet as of its bucket's end, the last as of `to`. `total` is one
 * column at `to`. Everything else is `GroupedBalanceSheetQuery`'s.
 */
export interface BalanceSheetColumnsQuery extends Omit<GroupedBalanceSheetQuery, "asOf"> {
    from?: string;
    to?: string;
    interval?: "total" | "monthly" | "quarterly" | "yearly";
}
export interface IncomeStatementQuery {
    from?: string;
    to?: string;
    depth?: number;
}
/**
 * The grouped income statement's query. The commodity params are the
 * Commodities control's, as on the balance sheet. `compare` is optional
 * because the engine's default (the previous equal-length window) is what the
 * Total statement shows.
 */
export interface GroupedIncomeStatementQuery extends CommodityParams, ReportFilterQuery {
    from?: string;
    to?: string;
    compare?: "previous" | "none";
    /**
     * `total` (the engine's default) is one column beside the prior window's;
     * anything else is one column per bucket plus their Total, with no
     * comparison — so it must travel with `compare: "none"`.
     */
    interval?: string;
    /** Clip each group's outline rows to this many account segments. Absent = unlimited. */
    depth?: number;
    /** Add the Budget column: every row and total gains a `budget` figure. */
    budget?: boolean;
}
/**
 * The flow graphs' query (the Sankey diagrams above the P&L's boxes): the
 * statement's window and the statement's commodity choice, so the diagrams
 * decompose the figures in the boxes below them. No `compare`: neither graph
 * has a comparison column.
 */
export interface IncomeStatementFlowsQuery extends CommodityParams, ReportFilterQuery {
    from?: string;
    to?: string;
}
/**
 * Cash flow's window is EITHER `from`/`to` (what the tab sends; `interval:
 * "total"` is one column over the range) OR the legacy `end`/`count`, never
 * both — the engine refuses the mix.
 */
export interface CashFlowQuery extends ReportFilterQuery {
    from?: string;
    to?: string;
    end?: string;
    interval?: string;
    count?: number;
    depth?: number;
}
/**
 * Net worth's query. It always values: with no commodity params it is market
 * value (hledger `-V`), and `value: "none"` is refused.
 */
export interface NetWorthQuery extends Omit<CommodityParams, "value">, ReportFilterQuery {
    end?: string;
    interval?: string;
    count?: number;
    depth?: number;
    value?: "market" | "cost";
}
export interface BudgetQuery extends ChosenParams, ReportFilterQuery {
    end?: string;
    interval?: string;
    count?: number;
    depth?: number;
    /** Case-insensitive periodic-rule description filter; absent/empty = all rules. */
    budgetDesc?: string;
    /** The client's today: the summary's pace is measured at it, so the server's time zone cannot move a bar. */
    asOf?: string;
}

/**
 * `?end=&interval=&count=&depth=` plus the Commodities choice — the
 * unbudgeted categories under the bars.
 *
 * Deliberately the same params as {@link BudgetQuery} minus `budgetDesc`:
 * the gaps have to answer for the same window and commodity the bars do, and
 * a description filter over the rules cannot narrow "what does my budget not
 * mention".
 */
export interface BudgetGapsQuery extends ChosenParams, ReportFilterQuery {
    end?: string;
    interval?: string;
    count?: number;
    depth?: number;
}

// --- Projections ------------------------------------------------
//
// The scenario travels in a request BODY rather than a query string, which is
// the whole point of `POST /api/projections/run`: live editing has to project
// what is on screen, saved or not. These mirror the `*In` structs in
// `crates/ledgeline-server/src/projections_api.rs`; `scenarioToWire` builds
// them. Every optional field is sent as an explicit `null`, matching the way
// they arrive.

/** `?end=&count=&depth=` — the seed window. Deliberately NO `interval`: the seeded lines are monthly averages. */
export interface ProjectionSeedQuery {
    end?: string;
    /** How many monthly buckets the unbudgeted averages are taken over. */
    count?: number;
    depth?: number;
}

/** A single-commodity amount on the way out. `precision` is the DISPLAY precision, and the growth curve is wrong without it. */
export interface WireAmountIn {
    commodity: string;
    quantity: WireDec;
    precision: number;
    /**
     * The cost and lot exactly as served, never on an opening balance. Left
     * out, a save still keeps the file's own, but a run and a preview then
     * price the amount without them.
     */
    annotation?: string;
    /**
     * The quantity `annotation` was served on, once the quantity has been
     * edited: the engine moves a total cost or lot to the new quantity at the
     * same unit price. Sent only beside an `annotation`.
     */
    annotatedQuantity?: WireDec;
}

/**
 * A recurrence on the way out: only `raw` is read back.
 *
 * The server re-parses it through the journal's own grammar, which is what
 * guarantees a projected line fires on the days the same line fires on once it
 * is saved to disk and read back.
 */
export interface WirePeriodIn {
    raw: string;
}

export interface WireGrowthIn {
    /** A FRACTION (0.03), never a percentage. */
    rate: WireDec;
    /** `week` | `month` | `year`. */
    unit: string;
}

export interface WireScenarioLineIn {
    id: string;
    group: string;
    /**
     * `flow` | `asset`. The asset/flow discriminator is EXPLICIT on the wire and
     * must never be inferred from `account`: `assets:cash` is a legitimate flow
     * (the destination of a raise) and a legitimate asset row, and a reader that
     * guessed would reclassify one of them on every round trip.
     */
    role: string;
    account: string;
    /**
     * For a flow, signed as the journal writes it: revenue negative, expenses
     * positive. For an ASSET row, the per-period CONTRIBUTION — zero when the
     * balance only compounds, which is the `$0` posting the file carries.
     */
    amount: WireAmountIn;
    // The server also takes an optional `entry`, a magnitude it signs by the
    // account's type. The SPA never sends it: an amount is typed
    // and sent signed as the file writes it.
    period: WirePeriodIn;
    growth: WireGrowthIn | null;
    /**
     * Asset rows only: an override of the journal's balance at the projection
     * start. `null` means "use the journal's". Sending one on a flow row is a
     * 400 — a flow has no balance to open.
     */
    opening: WireAmountIn | null;
    note: string;
    /** The account the line balances against; `null` lets the engine pick its default. */
    counter: string | null;
    /** Asset rows only: the gains account; `null` is `equity:unrealized gains`. */
    gains: string | null;
    /** `journal` | `unbudgeted`. An unrecognized value is a 400, not a silent fallback. */
    source: string;
    /** The posting's own comment, as it was served; `""` for none. */
    comment: string;
    /** The rule's header comment; the engine writes the first line's. */
    ruleComment: string;
}

export interface WireEventPostingIn {
    account: string;
    amount: WireAmountIn;
    /** The posting's own comment; `""` for none. */
    comment: string;
}

export interface WireScenarioEventIn {
    id: string;
    date: string;
    description: string;
    postings: WireEventPostingIn[];
    /** The account the event balances against, or `null`. */
    counter: string | null;
    /** The block's header comment; `""` for none. */
    comment: string;
}

/**
 * One layout item on the way out: `LayoutItem` handed back, with
 * an EDITED attached comment as `attachedText` (display text, no `; `) in place
 * of `attached`. At most one of the two. `raw` may be echoed; it is dropped.
 */
export interface WireLayoutItemIn {
    kind: string;
    key: string;
    origin: number | null;
    disabled: boolean;
    attached?: string;
    attachedText?: string;
}

/**
 * One comment piece on the way out: `{key, raw}` unchanged, or
 * `{key, style, text, previous?}` edited — `previous` being the `raw` it was
 * served with, whose framing an edited section keeps.
 */
export type WireCommentIn = {key: string; raw: string; style?: string} | {key: string; style: string; text: string; previous?: string};

/** One piece of file text on the way out: its key only. The engine writes the file's own bytes. */
export interface WireFixedIn {
    key: string;
}

export interface WireScenarioIn {
    name: string;
    created: string | null;
    updated: string | null;
    lines: WireScenarioLineIn[];
    events: WireScenarioEventIn[];
    /** `; cash:` — the scenario's default counter-account, or `null`. */
    cash: string | null;
    /**
     * Each `= QUERY` rule with the block it came from: its text handed back as
     * it came (the engine re-reads it), or — once edited — its form, which the
     * engine renders. Exactly one of the two.
     */
    autoRules: ({block: number | null; key: string; raw: string} | {block: number | null; key: string; form: WireAutoRuleFormIn})[];
    /** The scenario file's own account types, handed back as the engine served them. Optional for older bodies. */
    accountTypes?: Record<string, string>;
    /** The scenario file's own directives, handed back as the engine served them. Optional for older bodies. */
    declarations?: string;
    /**
     * The file's pieces in order. ABSENT means "derive it", which
     * keeps every comment, disabled entry and piece of file text where it is in
     * the file — what every save sends until the list editor.
     * Present, it must name every line group, one-off, `=` rule and comment
     * exactly once (a 400 otherwise). A render sends at most one item.
     */
    layout?: WireLayoutItemIn[];
    /** The comment pieces the layout names. */
    comments?: WireCommentIn[];
    /** The file text the layout names. */
    fixed?: WireFixedIn[];
}

/**
 * The whole `POST /api/projections/render` body.
 *
 * `scenario` holds the entry `key` names and at most one layout item, its own;
 * with none, the entry renders enabled and with no attached comment. It may
 * hold the rest of the scenario too, which is not rendered — but a step
 * change's `line:` tag is decided over every line it holds, so send the whole
 * scenario for the exact tag a save writes.
 */
export interface RenderProjectionBody {
    scenario: WireScenarioIn;
    /** A rule's `group`, a one-off's `id`, an `=` rule's or a comment's `key`. */
    key: string;
}

/** The whole `POST /api/projections/run` body. */
export interface RunProjectionBody {
    scenario: WireScenarioIn;
    /** The caller's today; the projection starts at the first incomplete period. */
    asOf?: string;
    interval?: string;
    count?: number;
    /** Full actual periods the statements show before the forecast (default 2, `0` allowed). */
    lookback?: number;
    depth?: number;
    /** Show in: the balance sheet and cash are valued into it, and the income statement converts into it. */
    valueIn?: string;
    /**
     * The income statement's Commodities choice beside `valueIn`, read as the
     * Reports P&L reads it. Sent only when it differs from as recorded.
     */
    value?: "market" | "cost" | "none";
    atCost?: boolean;
    only?: readonly string[];
    except?: readonly string[];
    /** Ask for the Accounts reading (`accounts` is null in the answer otherwise). */
    accounts?: {empty: boolean};
    /** Ask for the generated transactions (`journal` is null in the answer otherwise). */
    journal?: boolean;
    /** Compare vs actuals (`compare` is null in the answer otherwise). Sent only when true, so an older engine still answers an unticked page. */
    compare?: true;
}

/**
 * The whole `PUT /api/projections/{*id}` body.
 *
 * `revision: ""` means CREATE — the same `NEW_FILE_REVISION` spelling
 * `SaveRulesBody` uses, so the SPA has one convention for "there is no file
 * yet" rather than three. Anything else is an edit against bytes that exist,
 * and a mismatch is the 409 the picker surfaces as "it changed on disk".
 *
 * `created`/`updated` inside the scenario are IGNORED by the server, which
 * sets them from its own clock. Sending them back is harmless and keeps this
 * body the shape the GET handed out.
 */
export interface SaveScenarioBody {
    revision: string;
    scenario: WireScenarioIn;
}

/** `?account=&interval=&count=&asOf=` — the budget editor's history strip. */
export interface BudgetReferenceQuery {
    /** Required: matched inclusively against itself and its subaccounts. */
    account: string;
    interval?: string;
    count?: number;
    asOf?: string;
}
export interface InsightsQuery extends CommodityParams, ReportFilterQuery {
    /** Inclusive comparison-span start (YYYY-MM-DD). */
    start?: string;
    /** Inclusive comparison-span end (YYYY-MM-DD). */
    end?: string;
    /** Comma-separated account prefixes excluded from cost of living; absent = server default. */
    exclude?: string;
}
/** `GET /api/saas`: the startup metrics for an Insights span. */
export interface SaasQuery extends ReportFilterQuery {
    /** Inclusive comparison-span start (YYYY-MM-DD), as `/api/insights`. */
    start?: string;
    /** Inclusive comparison-span end (YYYY-MM-DD). */
    end?: string;
    /** Comma-separated dimension keys to break down by; absent = the server default (`segment,product,class,region`). */
    dims?: string;
    /** `"customers"` adds the per-customer monthly matrix (the export's Customer MRR sheet). */
    detail?: "customers";
    /**
     * Today, as the browser sees it (YYYY-MM-DD): a month counts as complete
     * only if it ends on or before min(end, asOf). Absent = the server's today.
     */
    asOf?: string;
}
export interface SubscriptionsQuery extends ChosenParams, ReportFilterQuery {
    asOf?: string;
    /** Months of history to scan (default 24). */
    lookback?: number;
    /** Charges needed before a monthly cadence is believed (default 5). */
    minMonthly?: number;
    /** Charges needed before an annual cadence is believed (default 2). */
    minAnnual?: number;
}
/**
 * A holdings route's query. The Commodities params (`CommodityParams`) say
 * what the money is shown in: as recorded (each holding in the currency it
 * is quoted in) unless `valueIn` names one to convert everything to, and
 * `only`/`except` keep holdings by that currency. `atCost` is never sent.
 */
export interface HoldingsQuery extends ChosenParams, ReportFilterQuery {
    asOf?: string;
    /** Comma-separated subtree roots; empty = all accounts. */
    accounts?: string;
    mode?: "include" | "exclude";
    /**
     * Optional gain-window start (YYYY-MM-DD). Absent/empty ⇒ all-time gain
     * (marketValue − basis). When set, the engine returns a WINDOWED gain
     * (marketValue − value-at-gainSince); the response JSON keys are unchanged.
     */
    gainSince?: string;
    /**
     * The holdings filter, comma-separated: commodity symbols on
     * the stock routes (wire `symbols=`), account names on the Other routes
     * (wire `rows=`). Empty/absent = every row. The table's request never
     * sends it; the stat tiles' and the chart's do.
     */
    holdings?: string;
    /**
     * Value today's point with the engine's cached intraday quotes
     * (wire `live=1`). The engine ignores it unless asOf is today, and
     * never reaches the network for it — `refreshIntraday` is what fetches.
     */
    live?: boolean;
}
export interface HoldingsSeriesQuery extends HoldingsQuery {
    /** `daily|weekly|monthly|quarterly|yearly`, or `auto` alongside `since`. */
    interval?: string;
    count?: number;
    /**
     * Start the series here instead of `count` buckets back: `YYYY-MM-DD`, or
     * `inception` for the scope's first holding activity on that tab. Exclusive
     * with `count`.
     */
    since?: string;
    /** The y-axis anchor horizon: the response then carries `anchor: {min, max}`. */
    anchor?: "1yr" | "5yr" | "all";
}
/**
 * The Other-holdings query: the stock query's params, verbatim.
 *
 * Same scope, same `mode`, same `gainSince` window and the same Commodities
 * choice — deliberately, because the scope bar and the control drive both
 * tabs and a control that meant two things would be a lie.
 */
export type OtherHoldingsQuery = HoldingsQuery;
export type OtherHoldingsSeriesQuery = HoldingsSeriesQuery;
/** The benchmark overlay: the stock series' window params, plus which benchmarks. */
export interface HoldingsBenchmarksQuery extends HoldingsSeriesQuery {
    /** Comma-separated catalog symbols, e.g. `SPY,QQQ`. */
    symbols: string;
}

/** A saved change to the journal that `undoChange` can take back. */
export interface UndoableChange {
    id: number;
    /** What it did, in the engine's words: "Deleted Corner Shop". */
    what: string;
}

/** `POST /api/edit/undo`'s answer. */
export interface UndoneChange {
    what: string;
    /** The transaction as it is again; absent when undoing took one away. */
    index?: number;
    /** What the next undo would take back. */
    next?: UndoableChange;
}

/** Cancellation + deadline for one client's requests; see `REQUEST_TIMEOUT_MS`. */
export interface LedgelineApiOptions {
    signal?: AbortSignal;
    timeoutMs?: number;
    /**
     * Hears of each change a write made that can be undone (its answer's
     * `undo`), whichever route made it.
     */
    onUndoable?: (change: UndoableChange) => void;
}

export class LedgelineApi {
    readonly baseUrl: string;
    private readonly signal?: AbortSignal;
    private readonly timeoutMs: number;
    private readonly onUndoable?: (change: UndoableChange) => void;

    constructor(baseUrl: string, options?: LedgelineApiOptions) {
        this.baseUrl = baseUrl.replace(/\/+$/, "");
        this.signal = options?.signal;
        this.onUndoable = options?.onUndoable;
        this.timeoutMs = options?.timeoutMs ?? REQUEST_TIMEOUT_MS;
    }

    /**
     * GET a native route, returning raw unknown JSON; pass through a
     * nativeDecode.* decoder separately.
     *
     * A 404 means "not the engine" unless `on404` says otherwise: a route that
     * addresses a FILE answers 404 for a file that is not there, and that must
     * not read as a missing engine. `on404` gets the server's own sentence.
     */
    private async getJson(route: string, on404?: (message: string) => Error): Promise<unknown> {
        return this.getWith(
            route,
            async (response) => {
                try {
                    return (await response.json()) as unknown;
                } catch (cause) {
                    // 200 but not JSON (an HTML page from a non-engine server) — same "not the engine" signal.
                    throw new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE, {cause});
                }
            },
            on404
        );
    }

    /** `GET route`, its successful answer read by `read`. */
    private async getWith<T>(route: string, read: (response: Response) => Promise<T>, on404?: (message: string) => Error): Promise<T> {
        const url = `${this.baseUrl}${route}`;
        return withDeadline(`GET ${url}`, this.timeoutMs, this.signal, async (signal) => {
            let response: Response;
            try {
                // no-store: report data must always come from the live engine, never the HTTP cache
                response = await fetch(url, {headers: authHeaders({Accept: "application/json"}), cache: "no-store", signal});
            } catch (cause) {
                throw new ApiUnreachableError(`Cannot reach the Ledgeline engine at ${this.baseUrl} (network or CORS failure)`, {cause});
            }
            // A server without the native routes (not the Ledgeline engine) 404s here.
            if (response.status === 404) {
                if (on404 !== undefined) throw on404(usableErrorBody(await response.text().catch(() => "")));
                throw new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE);
            }
            if (!response.ok) {
                const message = await readErrorBody(response, `GET ${url}`);
                // The write path types its 400s as ValidationError; this is the
                // same fact on a read — the engine is answering fine, and the
                // JOURNAL is what needs fixing — so it must not wear the class
                // every consumer reads as "check your connection". A 5xx with
                // the engine's own sentence is an EngineError for the same
                // reason. Everything else non-OK (401, a proxy, a bodyless
                // 5xx) still does mean the engine cannot usefully be reached
                // from here.
                if (response.status === 400) {
                    throw namedRefusal(response, message) ?? new EngineRefusalError(message);
                }
                // What was asked for can't be, as the books stand: the engine is there.
                if (response.status === 409) throw new ConflictError(message);
                if (response.status >= 500 && message !== fallbackLine(response, `GET ${url}`)) {
                    throw new EngineError(message, response.status);
                }
                throw new ApiUnreachableError(message);
            }
            return read(response);
        });
    }

    /**
     * Every problem the badge counts and the drawer lists (decode with
     * `decodeDiagnostics`): the engine diagnostics plus the local check rules,
     * as of `today` — the browser's LOCAL date, so the server's zone never
     * decides what counts as "in the future". `limit` caps the entries without
     * changing `count`/`maxSeverity`; the badge asks for none. `showHidden`
     * lists the findings the user hid too, each marked with why.
     */
    diagnostics(today: string, limit?: number, showHidden = false): Promise<unknown> {
        return this.getJson(`/api/diagnostics${queryString({today, limit, hidden: showHidden ? 1 : undefined})}`);
    }

    /**
     * `POST /api/diagnostics/ignore`: hide `rule` (or, with null, every rule) on
     * transaction `tindex` through its `problems:` tag, merged server-side.
     * `generation` is the one the finding was listed from (409 when it moved).
     */
    ignoreProblem(body: {tindex: number; rule: string | null; generation: string}): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/diagnostics/ignore", 200, body);
    }

    /** `POST /api/books/ignore-problems-through`: set (or, with null, clear) the Problems cutoff. */
    ignoreProblemsThrough(date: string | null): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/books/ignore-problems-through", 200, {date});
    }

    /**
     * WHICH journal this engine has open: `{"title": …, "file": …}`, both
     * nullable (decode with `decodeJournalInfo`).
     *
     * `title` is the engine's own derivation — the journal's first-line comment,
     * else the containing folder's name — and `file` is the BARE filename of the
     * main journal file, never a path. The app bar shows the first and hovers the
     * second, so somebody keeping several entities can see which set of books is
     * on screen without reading the port number.
     *
     * Its own route rather than a field on `/transactions`, for the reason
     * `diagnostics` has one: that endpoint is a byte-for-byte hledger-web
     * emulation whose parity comparator rejects any unexpected key.
     */
    journalInfo(): Promise<unknown> {
        return this.getJson("/api/journal");
    }

    /**
     * Cash and short-term-liability balances as of `asOf` (the CLIENT's local
     * date), every commodity at once (decode with `decodeCashBalances`). The
     * whole journal, ignoring the filter bar — a balance is cumulative.
     */
    cashBalances(asOf: string, commodity: ChosenParams = {}): Promise<unknown> {
        return this.getJson(`/api/balances/cash${queryString({asOf, ...commodityParams(commodity)}, COMMODITY_LIST_KEYS)}`);
    }

    /**
     * One window of the filtered journal (decode with `decodeRowsPage`): rows in
     * display order (`desc`, newest first) or its exact reverse (`asc`), each
     * with its check findings as of `today`. `total` is the whole filtered count.
     * A linked transfer pair is ONE row unless `collapse` is
     * false, which serves every transaction as its own row (an export).
     */
    journalRows(
        filter: JournalQueryFilter,
        window: {offset: number; limit: number; order?: "asc" | "desc"; today: string; collapse?: boolean},
        pin: RunningPinQuery | null = null,
        recognition: RecognitionRowsQuery | null = null
    ): Promise<unknown> {
        const {collapse, ...rest} = window;
        const running = pin === null ? {} : {balance: pin.account, balanceCommodity: pin.commodity ?? undefined};
        return this.getJson(
            `/api/journal/rows${queryString(
                {
                    ...filterParams(filter),
                    ...rest,
                    ...running,
                    collapse: collapse === false ? "false" : undefined,
                    ...recognitionParams(recognition),
                },
                ["balanceCommodity"]
            )}`
        );
    }

    /**
     * Every row's height for the filtered view before any row loads (decode
     * with `decodeJournalLayout`): the same rows in the same order
     * as `journalRows` with the same filter, pin and recognition mode. Only
     * whether an account is pinned matters (a pin turns recognition grouping
     * off), so the pinned commodity is not sent.
     */
    journalLayout(filter: JournalQueryFilter, pin: RunningPinQuery | null = null, recognition: RecognitionRowsQuery | null = null): Promise<unknown> {
        return this.getJson(
            `/api/journal/layout${queryString({
                ...filterParams(filter),
                balance: pin?.account,
                ...recognitionParams(recognition),
            })}`
        );
    }

    /**
     * The filtered view's transactions as a plain hledger journal (text):
     * the same filter as `journalRows`, every kept transaction (both halves
     * of a transfer), with the header dated `today`. What "Export as hledger
     * journal" saves.
     */
    async journalHledger(filter: JournalQueryFilter, today: string): Promise<string> {
        const url = `${this.baseUrl}/api/journal/export/hledger${queryString({...filterParams(filter), today})}`;
        return withDeadline(`GET ${url}`, this.timeoutMs, this.signal, async (signal) => {
            let response: Response;
            try {
                response = await fetch(url, {headers: authHeaders({Accept: "text/plain"}), cache: "no-store", signal});
            } catch (cause) {
                throw new ApiUnreachableError(`Cannot reach the Ledgeline engine at ${this.baseUrl} (network or CORS failure)`, {cause});
            }
            if (response.status === 404) throw new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE);
            if (!response.ok) {
                if (response.status === 400) throw new EngineRefusalError(await readErrorBody(response, `GET ${url}`));
                const text = await response.text().catch(() => "");
                throw unmappedFailure(response.status, usableErrorBody(text), `GET ${url} responded ${response.status}`);
            }
            return response.text();
        });
    }

    /**
     * The pinned subtree's commodities (most postings first) and its balance
     * assertions per commodity in evaluation order (decode with
     * `decodeRunningInfo`) — the pin chip's picker, "first failure" and
     * "narrow to gap". The whole journal, ignoring every filter. A 400 means
     * the account matches nothing.
     */
    journalRunning(account: string): Promise<unknown> {
        return this.getJson(`/api/journal/running${queryString({account})}`);
    }

    /**
     * The pinned subtree's balance at the end of every period of `from`–`to`
     * (decode with `decodeBalanceSeries`): the Balances tab's line while an
     * account is pinned. `commodity` null is the engine's default, exactly as
     * for the rows' `balanceCommodity`; an open `from` is the subtree's first
     * posting, an open `to` is `today`. The whole journal counts toward every
     * value — the range only sets the window. A 400 means the account matches
     * nothing.
     */
    journalRunningSeries(query: {account: string; commodity: string | null; from: string | null; to: string | null; today: string}): Promise<unknown> {
        return this.getJson(
            `/api/journal/running/series${queryString(
                {
                    account: query.account,
                    commodity: query.commodity ?? undefined,
                    from: query.from ?? undefined,
                    to: query.to ?? undefined,
                    today: query.today,
                },
                ["commodity"]
            )}`
        );
    }

    /**
     * The filtered view's footer total, big numbers and chart selectors (decode
     * with `decodeJournalSummary`), plus the review queues' sizes for the
     * toolbar badges — as of `review.today` when given, which the counts
     * depend on (they ignore the filter). `commodity` is Home's choice, which
     * the figures are read through; the debit and credit totals ignore it.
     */
    journalSummary(
        filter: JournalQueryFilter,
        review?: ReviewWindowQuery,
        recognition: RecognitionRowsQuery | null = null,
        commodity: ChosenParams = {}
    ): Promise<unknown> {
        const window = review === undefined ? {} : {today: review.today, reviewLimit: review.limit, reviewMaxDays: review.maxDays};
        return this.getJson(
            `/api/journal/summary${queryString({...filterParams(filter), ...window, ...recognitionParams(recognition), ...commodityParams(commodity)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** The insights pie, line or bars for the filtered view (decode with `decodeChart`), under Home's choice `commodity`. */
    journalChart(
        filter: JournalQueryFilter,
        chart: {
            mode: "pie" | "line";
            commodity: string;
            depth: number;
            category?: string;
            interval?: string;
            max?: number;
            group?: ChartGroupBy;
            similar?: "1";
        },
        commodity: ChosenParams = {}
    ): Promise<unknown> {
        return this.getJson(
            `/api/journal/chart${queryString({...filterParams(filter), ...chart, ...commodityParams(commodity)}, ["commodity", ...COMMODITY_LIST_KEYS])}`
        );
    }

    /** Where the transaction with tindex `index` sits in the filtered view (decode with `decodeRowPosition`). */
    journalPosition(filter: JournalQueryFilter, index: number, recognition: RecognitionRowsQuery | null = null): Promise<unknown> {
        return this.getJson(`/api/journal/position${queryString({...filterParams(filter), index, ...recognitionParams(recognition)})}`);
    }

    /**
     * One transaction by tindex, as a row (decode with `decodeRow`) — what the
     * edit popup opens on. Never `GET /api/transactions` (the collection): the
     * write probe above relies on that answering 405.
     */
    transaction(index: number, today: string): Promise<unknown> {
        return this.getJson(`/api/transactions/${index}${queryString({today})}`);
    }

    /**
     * The flat, unvalued balance sheet. Still here, and still exercised by the
     * hledger parity golden — the screen no longer uses it, but
     * `fixtures/native/v1/balancesheet.json` must stay byte-identical.
     */
    balanceSheet(query: BalanceSheetQuery = {}): Promise<unknown> {
        return this.getJson(`/api/reports/balancesheet${queryString({asOf: query.asOf, depth: query.depth})}`);
    }

    /** The grouped, market-valued balance sheet the Balance Sheet tab renders (decode with `decodeBalanceSheetReport`). */
    balanceSheetGrouped(query: GroupedBalanceSheetQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/balancesheet/grouped${queryString({asOf: query.asOf, depth: query.depth, ...commodityParams(query), ...reportFilterParams(query)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** The multi-period grouped balance sheet, pivoted (decode with `decodeBalanceSheetColumns`). */
    balanceSheetColumns(query: BalanceSheetColumnsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/balancesheet/columns${queryString(
                {
                    from: query.from,
                    to: query.to,
                    interval: query.interval,
                    depth: query.depth,
                    ...commodityParams(query),
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /**
     * The flat, unvalued income statement. Still here, and still exercised by
     * the hledger parity golden — the screen no longer uses it, but
     * `fixtures/native/v1/incomestatement.json` must stay byte-identical.
     */
    incomeStatement(query: IncomeStatementQuery = {}): Promise<unknown> {
        return this.getJson(`/api/reports/incomestatement${queryString({from: query.from, to: query.to, depth: query.depth})}`);
    }

    /** The grouped, market-valued income statement the P&L tab renders (decode with `decodeIncomeStatementReport`). */
    incomeStatementGrouped(query: GroupedIncomeStatementQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/incomestatement/grouped${queryString(
                {
                    from: query.from,
                    to: query.to,
                    ...commodityParams(query),
                    compare: query.compare,
                    interval: query.interval,
                    depth: query.depth,
                    budget: query.budget === true ? "1" : undefined,
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /** The two money-flow graphs the P&L tab draws above its boxes (decode with `decodeFlowReport`). */
    incomeStatementFlows(query: IncomeStatementFlowsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/incomestatement/flows${queryString({from: query.from, to: query.to, ...commodityParams(query), ...reportFilterParams(query)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /**
     * `GET /api/reports/accounts` — every account per period, each section read its own way (2026-10-28). Cash flow's window, plus `empty`,
     * plus the Commodities control's params (`only` replaces the old one-commodity `commodity`).
     */
    accounts(query: CashFlowQuery & {empty?: boolean} & CommodityParams = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/accounts${queryString(
                {
                    from: query.from,
                    to: query.to,
                    interval: query.interval,
                    depth: query.depth,
                    empty: query.empty === true ? "1" : undefined,
                    ...commodityParams(query),
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /** The statement of cash flows (decode with `decodeCashFlowStatement`), with the Commodities control's params. */
    cashFlow(query: CashFlowQuery & CommodityParams = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/cashflow${queryString(
                {
                    from: query.from,
                    to: query.to,
                    end: query.end,
                    interval: query.interval,
                    count: query.count,
                    depth: query.depth,
                    ...commodityParams(query),
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /** Net worth per period (decode with `decodePeriodReport`), always valued; see `NetWorthQuery`. */
    netWorth(query: NetWorthQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/reports/networth${queryString(
                {end: query.end, interval: query.interval, count: query.count, depth: query.depth, ...commodityParams(query), ...reportFilterParams(query)},
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /** Budget report (actuals vs. periodic-rule goals). Note: top-level /api/budget, NOT under /api/reports/. */
    budget(query: BudgetQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/budget${queryString(
                {
                    end: query.end,
                    interval: query.interval,
                    count: query.count,
                    depth: query.depth,
                    budgetDesc: query.budgetDesc,
                    asOf: query.asOf,
                    ...commodityParams(query),
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /** The revenue and expense no `~` rule budgets, over the same window (decode with `decodeBudgetGaps`). */
    budgetGaps(query: BudgetGapsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/budget/gaps${queryString(
                {end: query.end, interval: query.interval, count: query.count, depth: query.depth, ...commodityParams(query), ...reportFilterParams(query)},
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /**
     * A starting scenario built from the journal: its `~` rules plus one monthly
     * line per unbudgeted category (decode with `decodeScenario`).
     *
     * No `interval` param, deliberately — the seeded lines are monthly and their
     * figures are monthly averages, so an interval could only offer a window
     * whose buckets do not match the lines it produces.
     */
    projectionSeed(query: ProjectionSeedQuery = {}): Promise<unknown> {
        return this.getJson(`/api/projections/seed${queryString({end: query.end, count: query.count, depth: query.depth})}`);
    }

    /**
     * Project a scenario forward (decode with `decodeProjection`).
     *
     * A POST that writes nothing: the scenario travels in the body precisely so
     * that UNSAVED edits project. It is mapped like a write because that is the
     * only path with a body — except for its 404, which here means "this engine
     * predates projections" rather than "that thing is gone", the same reading
     * every GET on a native route gives it.
     */
    runProjection(body: RunProjectionBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/projections/run", 200, body, {404: () => new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE)});
    }

    /**
     * One entry's exact text, as a save would write it (decode
     * with `decodeRenderedEntry`): the editor's "Writes:" preview.
     *
     * A POST that reads and writes no file, mapped like `runProjection` — its
     * 404 means "this engine predates the render". A 400 carries the writer's
     * own sentence, the one a save of the same entry would refuse with.
     */
    renderProjectionEntry(body: RenderProjectionBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/projections/render", 200, body, {404: () => new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE)});
    }

    /**
     * Every `*.journal` file beside the open journal, `projection-*` first
     * (decode with `decodeProjectionIndex`).
     *
     * The scenario PICKER's list. Deliberately every journal rather than only
     * the ones Ledgeline wrote: "really any journal file with budget-like
     * entries could be used".
     */
    listProjections(): Promise<unknown> {
        return this.getJson("/api/projections");
    }

    /**
     * One journal file, read as a scenario (decode with `decodeScenarioFile`).
     *
     * Its 404 is the FILE's — renamed, deleted, or an id remembered from
     * another ledger — never "this engine predates projections": the tab only
     * asks once the listing has answered.
     */
    getProjection(id: string): Promise<unknown> {
        return this.getJson(
            `/api/projections/${encodeRulesId(id)}`,
            (message) => new NotFoundError(message || `There is no scenario file ${id} beside this journal.`)
        );
    }

    /**
     * Save a scenario to a file (decode with `decodeScenarioFile`).
     *
     * `body.revision === ""` creates, and the create is `O_EXCL` on the server —
     * so a 409 from THAT call means "a file already exists there", while a 409
     * from an update means "it changed on disk since you opened it". The two are
     * told apart by which revision was sent, not by the status.
     */
    saveProjection(id: string, body: SaveScenarioBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/projections/${encodeRulesId(id)}`, 200, body);
    }

    /**
     * Make `id` the scenario file the Projections tab opens, or (`null`) none
     * (decode with `decodeDefaultChange`).
     *
     * Only call it when the listing said `defaultSupported`: an older engine
     * has no such route and would read `default` as a file id.
     */
    setProjectionDefault(id: string | null): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/projections/default", 200, {id});
    }

    /** How much a filter picks, or why it can't be read: an answer, not a failure (decode with `decodeFilterPreview`). */
    filterPreview(place: FilterPlace, q: string): Promise<unknown> {
        return this.getJson(`/api/filter/preview${queryString({in: place, today: localToday(), q})}`);
    }

    /** What the word at the cursor could be, given the field's text on each side of it (decode with `decodeFilterSuggestions`). */
    filterSuggest(place: FilterPlace, before: string, after: string): Promise<unknown> {
        return this.getJson(`/api/filter/suggest${queryString({in: place, before, after})}`);
    }

    /** Filters to use where `text` finds nothing or can't be read (decode with `decodeFilterOffers`). */
    filterInstead(place: FilterPlace, text: string): Promise<unknown> {
        return this.getJson(`/api/filter/instead${queryString({in: place, text, today: localToday()})}`);
    }

    /**
     * The journal's search `text` narrowed to one bar of its chart (decode with
     * `decodeNarrowed`). A null `name` is the money with no payee, or without the
     * tag; `category` is the chart's, left out when it is of every account.
     */
    filterNarrow(text: string, bar: {by: string; name: string | null; similar: boolean; category?: string}): Promise<unknown> {
        return this.getJson(
            `/api/filter/narrow${queryString({text, by: bar.by, name: bar.name ?? undefined, similar: bar.similar ? "1" : undefined, category: bar.category}, ["name"])}`
        );
    }

    /** Filters over names these books have, for the syntax help (decode with `decodeFilterExamples`). */
    filterExamples(): Promise<unknown> {
        return this.getJson("/api/filter/examples");
    }

    /** Insights dashboard (period-over-period core metrics). */
    insights(query: InsightsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/insights${queryString({start: query.start, end: query.end, exclude: query.exclude, ...commodityParams(query), ...reportFilterParams(query)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** Startup metrics for an Insights span (decode with `decodeSaasReport`). */
    saas(query: SaasQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/saas${queryString({start: query.start, end: query.end, dims: query.dims, detail: query.detail, asOf: query.asOf, ...reportFilterParams(query)})}`
        );
    }

    /** Recurring monthly/annual charges inferred from expense history. */
    subscriptions(query: SubscriptionsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/subscriptions${queryString(
                {
                    asOf: query.asOf,
                    lookback: query.lookback,
                    minMonthly: query.minMonthly,
                    minAnnual: query.minAnnual,
                    ...commodityParams(query),
                    ...reportFilterParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    holdings(query: HoldingsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/holdings${queryString(
                {
                    asOf: query.asOf,
                    accounts: query.accounts,
                    mode: query.mode,
                    gainSince: query.gainSince,
                    symbols: query.holdings,
                    live: liveParam(query.live),
                    ...holdingsViewParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /**
     * `GET /api/holdings/lots`: each lot held on `asOf` in the
     * scope, with its cost, value and gains, and the gains realised per
     * account, in the currencies the Commodities choice shows the Stocks tab
     * in. Decode with `decodeHoldingsLots` (`./lotsDecode.ts`).
     */
    holdingsLots(query: Pick<HoldingsQuery, "asOf" | "accounts" | "mode" | "valueIn" | "only" | "except" | "q"> = {}): Promise<unknown> {
        return this.getJson(
            `/api/holdings/lots${queryString({asOf: query.asOf, accounts: query.accounts, mode: query.mode, ...holdingsViewParams(query)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** `GET /api/lots/status`: does the book use lots, what is tracked, and how the configured hledger reads them. */
    lotsStatus(): Promise<unknown> {
        return this.getJson("/api/lots/status");
    }

    /** `POST /api/lots/track`: write (or, with `null`, remove) the `lots:` tag on `commodity`'s directive. */
    trackLots(commodity: string, method: string | null): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/lots/track", 200, {commodity, method});
    }

    holdingsSeries(query: HoldingsSeriesQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/holdings/series${queryString({...seriesParams(query), symbols: query.holdings, anchor: query.anchor, live: liveParam(query.live)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /**
     * What the portfolio would be worth had its flows gone into each benchmark
     * instead (decode with `decodeBenchmarks`). May reach Yahoo Finance on the
     * server, so it is fetched only after the base chart has drawn.
     */
    /** The benchmarks the overlay can draw, in slot order (decode with `decodeBenchmarkCatalog`). */
    benchmarkCatalog(): Promise<unknown> {
        return this.getJson("/api/holdings/benchmarks/catalog");
    }

    holdingsBenchmarks(query: HoldingsBenchmarksQuery): Promise<unknown> {
        return this.getJson(
            `/api/holdings/benchmarks${queryString({symbols: query.symbols, ...seriesParams(query), [BENCHMARK_HOLDINGS_PARAM]: query.holdings}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** Non-stock, non-cash assets — a house, a van, a partnership (decode with `decodeOtherHoldingsReport`). */
    otherHoldings(query: OtherHoldingsQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/holdings/other${queryString(
                {
                    asOf: query.asOf,
                    accounts: query.accounts,
                    mode: query.mode,
                    gainSince: query.gainSince,
                    rows: query.holdings,
                    live: liveParam(query.live),
                    ...holdingsViewParams(query),
                },
                COMMODITY_LIST_KEYS
            )}`
        );
    }

    /**
     * The Other tab's value-over-time series. The response is the same
     * `WireHoldingsSeries` the stock series returns, byte for byte, so it decodes
     * with `decodeHoldingsSeries` and renders through `HoldingsTrend` with no new
     * chart code — the whole reason the engine reuses the type.
     *
     * `gainSince` is not sent, for the reason `holdingsSeries` does not send it:
     * the series is always all-time, and only the report's change column is
     * windowed.
     */
    otherHoldingsSeries(query: OtherHoldingsSeriesQuery = {}): Promise<unknown> {
        return this.getJson(
            `/api/holdings/other/series${queryString({...seriesParams(query), rows: query.holdings, anchor: query.anchor, live: liveParam(query.live)}, COMMODITY_LIST_KEYS)}`
        );
    }

    /** Every `*.rules` file beside the open journal, summarized (the imports file list). */
    listRules(): Promise<unknown> {
        return this.getJson("/api/rules");
    }

    /** One parsed rules document, item by item. */
    getRules(id: string): Promise<unknown> {
        return this.getJson(`/api/rules/${encodeRulesId(id)}`);
    }

    /**
     * The first few rows of the data file a rules file describes.
     *
     * A SIBLING prefix, not `/api/rules/{id}/preview`: axum 0.8 refuses to
     * register a suffix after a greedy wildcard, and the id genuinely contains
     * slashes. Same string, same validation, same resolution.
     */
    previewRules(id: string): Promise<unknown> {
        return this.getJson(`/api/rules-preview/${encodeRulesId(id)}`);
    }

    // -----------------------------------------------------------------------
    // Write path (edit endpoints). Success bodies are JSON; error bodies are
    // plain text, so `mutate` reads the body ONCE as text and either JSON-parses
    // it (on the expected status) or maps the status → the edit error taxonomy.
    // -----------------------------------------------------------------------

    /** Save a whole rules document. → 200, the saved document (decode with `decodeRulesDoc`). */
    saveRules(id: string, body: SaveRulesBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/rules/${encodeRulesId(id)}`, 200, body);
    }

    /**
     * Draft a rules file for a staged upload. → 200, the draft (decode with
     * `decodeRulesDraft`); 409 when a file of that id already exists.
     *
     * WRITES NOTHING — `saveRules` does, once the user is happy with the draft.
     * A `POST` on its own prefix rather than on `/api/rules`, because the id it
     * takes names a file that does not exist yet and so belongs to no id-keyed
     * route.
     */
    createRules(body: CreateRulesBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/rules-create", 200, body);
    }

    /** Every `alias` the journal declares (decode with `decodeAliasListing`). */
    listAliases(): Promise<unknown> {
        return this.getJson("/api/aliases");
    }

    /**
     * The main journal's `=` auto-posting rules and whether `--auto` is in
     * force → decode with `decodeAutoRules`.
     */
    listAutoRules(): Promise<unknown> {
        return this.getJson("/api/auto-rules");
    }

    /**
     * One change to one journal file's `=` rules. → 200,
     * the listing as it now is (decode with `decodeAutoRules`); 409 when the
     * file or the rule moved underneath the editor; 400 for a rule that cannot
     * be written, with the server's sentence.
     */
    saveAutoRule(body: SaveAutoRuleBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/auto-rules", 200, body);
    }

    /**
     * Rewrite one journal file's alias lines. → 200, that file at its new
     * revision (decode with `decodeAliasFileResponse`); 409 when the file moved
     * underneath the editor.
     *
     * The id is encoded segment by segment for the same reason a rules id is:
     * it genuinely contains slashes (`2026/2026.journal`) and they must survive
     * as path separators rather than as `%2F`.
     */
    saveAliases(journalId: string, body: SaveAliasesBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/aliases/${encodeRulesId(journalId)}`, 200, body);
    }

    /** Which alias names an import could keep on the accounts instead, and why the rest stay (decode with `decodeAliasMove`). */
    originalNames(): Promise<unknown> {
        return this.getJson("/api/import/original-names");
    }

    /** Move those names onto the accounts, in one save. → 200, as `originalNames`; 409 when a file moved underneath the editor. */
    keepOriginalNames(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/original-names", 200);
    }

    /** The `hledger.conf` in force and what Ledgeline reads from it (decode with `decodeHledgerConf`). */
    hledgerConf(): Promise<unknown> {
        return this.getJson("/api/hledger-conf");
    }

    /**
     * Set or clear general `--auto` and per-section `--depth` in the config
     * file in force — or create `hledger.conf` beside the journal when there is
     * none. → 200, the file as written (decode with `decodeHledgerConf`); 409
     * when it changed on disk since `revision`; 400 for a hijacked file or a
     * value a config file cannot hold.
     */
    saveHledgerConf(body: SaveHledgerConfBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/hledger-conf", 200, body);
    }

    /**
     * Every account the journal declares, and what the engine knows of every
     * account (decode with `decodeAccountListing`). `today` is the client's
     * date, for "This year" and the sparklines.
     */
    listAccounts(today?: string): Promise<unknown> {
        return this.getJson(`/api/accounts${queryString({today})}`);
    }

    /**
     * Rewrite several files' account lines in one save, all or nothing. → 200,
     * `{files}` at their new revisions (decode with `decodeAccountFilesResponse`);
     * 409 when any file moved.
     */
    saveAccountsMany(body: SaveManyBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/accounts", 200, body);
    }

    /**
     * Preview (`apply: false`) or apply a rename of an account and everything
     * under it (decode with `decodeRenamePreview`). 409 when the journal moved
     * since the preview's `base`.
     */
    renameAccount(request: RenameRequest): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/accounts/rename", 200, request);
    }

    /**
     * Rewrite one journal file's account lines. → 200, that file at its new
     * revision (decode with `decodeAccountFileResponse`); 409 when the file
     * moved underneath the editor.
     *
     * The id is encoded segment by segment for the reason `saveAliases`'s is.
     */
    saveAccounts(journalId: string, body: SaveAccountsBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/accounts/${encodeRulesId(journalId)}`, 200, body);
    }

    /**
     * Create an `accounts.journal` beside the main journal and `include` it. →
     * 200 (decode with `decodeCreatedAccountsFile`); 409 when the journal
     * already declares accounts, or when a file of that name is already there.
     *
     * Takes no body, for the reason `createBudgetFile` does not: there is
     * exactly one file this creates, at one place.
     */
    createAccountsFile(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/accounts/file", 200, {});
    }

    // --- File → New (wizard) ------------------------------------------------

    /** Whether this engine can create a ledger (the desktop app), and whether one is open (decode with `decodeNewLedgerStatus`). */
    newLedgerStatus(): Promise<unknown> {
        return this.getJson("/api/new-ledger");
    }

    /** The chart of accounts a kind of ledger starts with (decode with `decodeTemplate`). */
    newLedgerTemplate(kind: string): Promise<unknown> {
        return this.getJson(`/api/new-ledger/template?kind=${encodeURIComponent(kind)}`);
    }

    /**
     * Show the desktop's folder picker and wait for the user (decode with
     * `decodePickedFolder`). The answer names the folder by a one-time id, never
     * a path. Construct the client with a long `timeoutMs`: this waits on a person.
     * 501 without the desktop app.
     */
    pickNewLedgerFolder(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/new-ledger/folder", 200, {});
    }

    /** What the unlock page asks about the protected file the user picked (decode with `decodeStatus`). 404 when none waits. */
    newLedgerLocked(): Promise<unknown> {
        return this.getJson("/api/new-ledger/unlock");
    }

    /** Unlock the protected file the user picked, or try again without a password (decode with `decodeUnlockedPlace`). */
    unlockNewLedger(password: string | null): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/new-ledger/unlock", 200, password === null ? {} : {password});
    }

    /** The wizard is over: a protected file unlocked for it is locked again. The page may be going away, as with {@link patchUiPrefsOnUnload}. */
    leaveNewLedger(): void {
        this.sendOnUnload("POST", "/api/new-ledger/leave", {});
    }

    /** Write a new ledger into the picked folder and open it (decode with `decodeCreatedLedger`). 409 when the folder isn't empty or the choice expired. */
    createNewLedger(body: CreateLedgerBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/new-ledger", 200, body);
    }

    /** Open a fresh copy of the sample journal (decode with `decodeCreatedLedger`). */
    openSampleLedger(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/new-ledger/sample", 200, {});
    }

    // --- Ledgeline Invoicer (the Invoices page) ------------------------------

    /** Whether this host can open Ledgeline Invoicer on the open books, and how (decode with `decodeInvoicerStatus`). */
    invoicerStatus(): Promise<unknown> {
        return this.getJson("/api/invoicer");
    }

    /**
     * Open the open books in Ledgeline Invoicer (the desktop app). 501 without
     * the desktop app; a 500 carries the host's sentence ("Ledgeline Invoicer
     * isn't installed on this Mac").
     */
    openInvoicer(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/invoicer/open", 200, {});
    }

    // --- Reports > Custom: a block of a Ledgeline Reporter report ------------

    /** The block chosen for these books, drawn `width` px wide, or why it can't be (decode with `decodeCustomReport`). */
    customReport(width: number): Promise<unknown> {
        return this.getJson(`/api/custom-report${queryString({width})}`);
    }

    /** The block chosen as an Excel workbook: its table, and with `chart` the chart Excel draws from it. */
    customReportWorkbook(chart: boolean): Promise<ServedFile> {
        return this.getWith(
            `/api/custom-report/workbook${queryString({chart: chart ? "true" : undefined})}`,
            (response) => servedFile(response, "report.xlsx"),
            (message) => new EngineRefusalError(message)
        );
    }

    /** Whether those workbooks include the chart from now on (decode with `decodeChosen`). */
    includeCustomReportChart(include: boolean): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/include-chart", 200, {include});
    }

    /** The reports in the books' folder, each with the id the other calls take (decode with `decodeReportList`). */
    customReports(): Promise<unknown> {
        return this.getJson("/api/custom-report/reports");
    }

    /**
     * Show the desktop's file picker and wait for the user (decode with
     * `decodeBrowsedReport`). Construct the client with a long `timeoutMs`:
     * this waits on a person. 501 without the desktop app.
     */
    browseCustomReport(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/browse", 200, {});
    }

    /** What a report can show, by title (decode with `decodeReportBlocks`). */
    customReportBlocks(report: string): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/blocks", 200, {report});
    }

    /** One of a report's blocks, drawn (decode with `decodeReportBlock`). */
    previewCustomReport(report: string, index: number, width: number): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/preview", 200, {report, index, width});
    }

    /** Show that block from now on (decode with `decodeChosen`). */
    chooseCustomReport(report: string, index: number): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/choose", 200, {report, index});
    }

    /** Open Ledgeline Reporter at the chosen report. 501 without the desktop app; a 500 carries the host's sentence. */
    openInReporter(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/custom-report/open", 200, {});
    }

    /** Every budget goal the journal declares (decode with `decodeBudgetListing`). */
    listBudgetLines(): Promise<unknown> {
        return this.getJson("/api/budget/lines");
    }

    /**
     * Apply one change to one journal file's budget goals. → 200, that file at
     * its new revision (decode with `decodeBudgetFileResponse`); 409 when the
     * file moved underneath the editor.
     *
     * The id is encoded segment by segment for the same reason a rules id is: it
     * genuinely contains slashes (`2026/2026.journal`) and they must survive as
     * path separators rather than as `%2F`.
     */
    saveBudgetLines(journalId: string, body: SaveBudgetLinesBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/budget/lines/${encodeRulesId(journalId)}`, 200, body);
    }

    /**
     * Create a `budget.journal` beside the main journal and `include` it. → 200
     * (decode with `decodeCreatedBudgetFile`); 409 when the journal already has
     * budget rules, or when a file of that name is already there.
     *
     * Takes no body: there is exactly one file this creates, at one place, and a
     * request that could name either would be a request to write somewhere the
     * user has not been shown.
     */
    createBudgetFile(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/budget/file", 200, {});
    }

    /** One account's recent actuals, period by period (decode with `decodeAccountReference`). */
    budgetReference(query: BudgetReferenceQuery): Promise<unknown> {
        return this.getJson(`/api/budget/reference${queryString({account: query.account, interval: query.interval, count: query.count, asOf: query.asOf})}`);
    }

    /** Which currently-held stock symbols need a quote, and where each one's prices go (decode with `decodePricesStatus`). */
    getPricesStatus(): Promise<unknown> {
        return this.getJson("/api/prices/status");
    }

    /**
     * Refresh the engine's in-memory intraday quotes for
     * every held stock symbol, or just `symbols`. → 200 (decode with
     * `decodeIntradayResponse`). The engine skips a symbol quoted in the last
     * 15 minutes and stops the round on a rate limit; nothing is written to any
     * file. A following `live=1` read is what shows the quotes.
     */
    refreshIntraday(symbols?: readonly string[]): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/prices/intraday", 200, symbols === undefined ? {} : {symbols});
    }

    /**
     * Fetch every currently-held symbol's latest close from Yahoo Finance and
     * write each to its own file: where that symbol's prices already are, else
     * `prices/<SYM>.prices` when the journal keeps that layout, else
     * `journalId` (when given) or the engine's default — which, in a journal
     * with no prices at all, creates `prices/` and `include`s it. → 200, every
     * symbol's outcome and file (decode with `decodePricesUpdateResponse`).
     */
    updatePrices(journalId?: string): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/prices/update", 200, journalId === undefined ? {} : {journalId});
    }

    /**
     * How each of `symbols` divides by asset class, sector, industry, security
     * type, category and risk — commodity tags over Yahoo Finance (decode with
     * `decodeHoldingsProfiles`). The engine omits symbols the journal does not
     * know, and never fails because Yahoo did: it answers from tags and says so.
     */
    getHoldingsProfiles(symbols: readonly string[]): Promise<unknown> {
        return this.getJson(`/api/holdings/profiles${queryString({symbols: symbols.join(",")})}`);
    }

    /** ADD a whole transaction. → 201 `{index, transaction}`. */
    addTransaction(body: AddTransactionBody): Promise<MutationResult> {
        return this.mutate<MutationResult>("POST", "/api/transactions", 201, body);
    }

    // These three change whatever is at `index`, so each says which text it is
    // for: a 409 (`ConflictError`) once the entry there reads otherwise.

    /** REPLACE the whole transaction at `index`. → 200 `{index, transaction}`. */
    replaceTransaction(index: number, fingerprint: string, body: ReplaceTransactionBody): Promise<MutationResult> {
        return this.mutate<MutationResult>("PUT", `/api/transactions/${index}${queryString({fingerprint})}`, 200, body);
    }

    /** SURGICAL partial edit of `index` (send only changed fields). → 200 `{index, transaction}`. */
    patchTransaction(index: number, fingerprint: string, patch: PatchTransactionBody): Promise<MutationResult> {
        return this.mutate<MutationResult>("PATCH", `/api/transactions/${index}${queryString({fingerprint})}`, 200, patch);
    }

    /** DELETE the transaction at `index`. → 200 `{deletedIndex, remaining}`. */
    deleteTransaction(index: number, fingerprint: string): Promise<DeleteResult> {
        return this.mutate<DeleteResult>("DELETE", `/api/transactions/${index}${queryString({fingerprint})}`, 200);
    }

    /**
     * Apply every edit as ONE: one lock, one re-parse, one save.
     * → 200 `{generation, edited}` (decode with `decodeBatchResult`). A stale
     * fingerprint is a 409 (`ConflictError`) naming the transaction; an op the
     * engine cannot take is a 400 (`ValidationError`) starting
     * `transaction #N:`. Nothing is written on any failure.
     */
    batchTransactions(body: BatchTransactionsBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/transactions/batch", 200, body);
    }

    // Matching an account to its statement. `#lib/reconcile/wire.ts` names the
    // routes, their bodies and what they answer.

    /** `GET /api/reconcile/<route>`. A 404 is the engine's own sentence: no such account or statement. */
    reconcileRead(route: string, query: Record<string, string | undefined>): Promise<unknown> {
        return this.getJson(`/api/reconcile/${route}${queryString(query)}`, (message) => new NotFoundError(message || "There is nothing to reconcile here."));
    }

    /** Any other `/api/reconcile/<route>`. A 409 (`ConflictError`): read it again. */
    reconcileWrite(method: "POST" | "PUT" | "DELETE", route: string, body?: unknown): Promise<unknown> {
        return this.mutate<unknown>(method, `/api/reconcile/${route}`, 200, body);
    }

    /** The changes the engine can still undo, newest first. */
    async undoableChanges(): Promise<UndoableChange[]> {
        return ((await this.getJson("/api/edit/undo")) as {changes: UndoableChange[]}).changes;
    }

    /**
     * Take back change `id`. A 409 (`ConflictError`) says which file has
     * changed since; a 404, that the change is no longer kept. Nothing is
     * written on either.
     */
    undoChange(id: number): Promise<UndoneChange> {
        return this.mutate<UndoneChange>("POST", "/api/edit/undo", 200, {id});
    }

    /**
     * The proposed transfer pairs (decode with `decodeMatches`),
     * earliest first, each half a review row with its fingerprint and
     * clearing-posting position, plus whether any clearing account is declared.
     */
    matches(query: MatchesQuery): Promise<unknown> {
        return this.getJson(`/api/matches${queryString({today: query.today, window: query.window, lookback: query.lookback, since: query.since})}`);
    }

    /**
     * The matcher for one transaction (decode with
     * `decodeTransactionMatches`): per unlinked clearing posting, its exact
     * partners at any gap, the suggested combinations it is in and the
     * opposite postings within ± the window, plus the links it already has.
     * 404 when there is no such transaction.
     */
    matchesFor(index: number, query: TransactionMatchesQuery): Promise<unknown> {
        return this.getJson(`/api/matches/for/${index}${queryString({today: query.today, window: query.window})}`);
    }

    /**
     * Link a pair or a group: a fresh `match` id on every clearing
     * posting, every rejection any carries cleaned up, and any description
     * edits — one write. → 200 (decode with `decodeMatchWrite`); 409 for a
     * stale fingerprint; 400 when the postings are not a legal link.
     */
    linkMatch(body: MatchPairBody | MatchGroupBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/link", 200, body);
    }

    /** "Not a match": a shared fresh `nomatch` id on both halves, plus any description edits. As `linkMatch`. */
    rejectMatch(body: MatchPairBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/reject", 200, body);
    }

    /** Unlink: remove `match:ID` from every posting carrying it. As `linkMatch`. */
    unlinkMatch(body: UnlinkMatchBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/unlink", 200, body);
    }

    /** "Forget rejection": remove `nomatch:VALUE` from every posting carrying it. As `linkMatch`. */
    forgetRejection(body: ForgetRejectionBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/forget", 200, body);
    }

    /** "Ignore this side": `match:ignore` on one posting. As `linkMatch`. */
    ignoreMatchHalf(half: WireMatchHalf): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/ignore", 200, {half});
    }

    /**
     * "Link all clear matches": every pair checked first (a stale or
     * illegal one refuses the lot before anything is written), then written
     * in batch-sized saves. → 200 (decode with `decodeLinkAll`).
     */
    linkAllMatches(body: LinkAllMatchesBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/matches/link-all", 200, body);
    }

    // -----------------------------------------------------------------------
    // Accrual recognition's routes. Decode with
    // `#lib/accrual/decode`. Every GET answers `{enabled: false}` when the
    // helpers are off for the ledger; every write then answers 409.
    // -----------------------------------------------------------------------

    /** `GET /api/accrual`: the gate, the roles, the recognition file and the badge counts. */
    accrualStatus(query: {
        today: string;
        lookback?: number;
        settlementLookback?: number;
        settlementTolerance?: number;
        settlementLead?: number;
    }): Promise<unknown> {
        return this.getJson(`/api/accrual${queryString(query)}`);
    }

    /** `GET /api/recognition/due`: the catch-up table. */
    recognitionDue(today: string): Promise<unknown> {
        return this.getJson(`/api/recognition/due${queryString({today})}`);
    }

    /** `GET /api/recognition/needs`: deferrals with no schedule inside the lookback (0 = all). */
    recognitionNeeds(query: {today: string; lookback?: number}): Promise<unknown> {
        return this.getJson(`/api/recognition/needs${queryString(query)}`);
    }

    /** `POST /api/recognition/post`: Post through a date. 409 on a stale `generation`. */
    recognitionPost(body: RecognitionPostBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/recognition/post", 200, body);
    }

    /** `GET /api/recognition/for/{index}`: one source transaction's schedules, renewal prefill and party suggestion. */
    recognitionFor(index: number, today: string): Promise<unknown> {
        return this.getJson(`/api/recognition/for/${index}${queryString({today})}`);
    }

    /** `POST /api/recognition/preview`: what a save would write. Writes nothing. */
    recognitionPreview(body: RecognitionSaveBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/recognition/preview", 200, body);
    }

    /** `POST /api/recognition/save`: the source transaction, then the rule groups or restatements. */
    recognitionSave(body: RecognitionSaveBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/recognition/save", 200, body);
    }

    /** `POST /api/recognition/file`: create the recognition file (409 when something is in the way). */
    recognitionCreateFile(): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/recognition/file", 200, {});
    }

    /** `POST /api/books/closed-through`: set (or, with null, clear) `[books] closed-through`. */
    booksClosedThrough(date: string | null): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/books/closed-through", 200, {date});
    }

    /** `POST /api/books/erase-leftovers`: erase what unprotected books left outside their folder, for every ledger. */
    async booksEraseLeftovers(): Promise<boolean> {
        const answer = await this.mutate<{erased?: unknown}>("POST", "/api/books/erase-leftovers", 200, {});
        return answer.erased === true;
    }

    /** `GET /api/settlements`: invoice/payment proposals and the open sides. */
    settlements(query: SettlementsQuery): Promise<unknown> {
        return this.getJson(`/api/settlements${queryString({...query})}`);
    }

    /** `GET /api/settlements/for/{index}`: one transaction's proposals and candidates, with no lookback. */
    settlementsFor(index: number, query: SettlementsQuery): Promise<unknown> {
        return this.getJson(`/api/settlements/for/${index}${queryString({...query})}`);
    }

    /** `POST /api/settlements/link`: link one invoice to its payment, with the fee edit for a short one. */
    settlementLink(body: SettlementLinkBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/settlements/link", 200, body);
    }

    /** `POST /api/settlements/link-all`: link every clear proposal. */
    settlementLinkAll(body: SettlementLinkAllBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/settlements/link-all", 200, body);
    }

    /**
     * One page of a review queue, newest first (decode with `decodeQueuePage`):
     * full rows with fingerprints, similarity keys and suggestions. `limit`
     * defaults to 100 for unknowns and 50 for recents.
     */
    reviewQueue(kind: "unknowns" | "recents", window: ReviewWindowQuery & {offset?: number}): Promise<unknown> {
        return this.getJson(`/api/review/queue${queryString({kind, ...window})}`);
    }

    /**
     * The transactions similar to `index` (decode with `decodeSimilarSet`):
     * unreviewed ones with the same similarity key, the precedent, and which of
     * them are among `queue` (the client's run).
     */
    reviewSimilar(index: number, today: string, queue: readonly number[] = []): Promise<unknown> {
        return this.getJson(`/api/review/similar/${index}${queryString({today, queue: queue.join(",")})}`);
    }

    /**
     * The journal transactions sharing similarity `key` (decode with
     * `decodeKeySimilarSet`): the staged-card twin of `reviewSimilar`, for a
     * transaction that is not in the journal yet. Its body's `index` is 0.
     */
    reviewSimilarKey(key: string, today: string): Promise<unknown> {
        return this.getJson(`/api/review/similar-key${queryString({key, today})}`);
    }

    /**
     * One transaction as a queue item, whether or not a queue holds it
     * (decode with `decodeReviewItem`): its row, fingerprint,
     * similarity key and suggestions, for the card's single-transaction mode.
     */
    reviewItem(index: number, today: string): Promise<unknown> {
        // An engine without the route says nothing; one that has it says which transaction isn't there.
        return this.getJson(`/api/review/item/${index}${queryString({today})}`, (message) =>
            message === "" ? new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE) : new NotFoundError(message)
        );
    }

    /**
     * A queue item's suggestions for a DESCRIPTION alone (decode
     * with `decodeDescriptionSuggestions`): the add form's "payee picked →
     * category". A suggestion a recurring charge backs carries `recurring`,
     * its usual amount and funding account.
     */
    reviewSuggest(description: string, today: string): Promise<unknown> {
        return this.getJson(`/api/review/suggest${queryString({description, today})}`);
    }

    /**
     * The rules files that could have produced journal transaction `index`
     * (decode with `decodeRulesFor`), best first. `no-store`: a
     * rules file can change without the journal changing.
     */
    reviewRulesFor(index: number): Promise<unknown> {
        return this.getJson(`/api/review/rules-for/${index}`);
    }

    /**
     * The live check for a rule built on a journal card (decode with
     * `decodeJournalRulePreview`): against the rules file's newest statement,
     * or the journal when there is none. `ok:false` is a 200 with hledger's
     * stderr. Writes nothing. Pass an AbortSignal in the constructor's options
     * to cancel a superseded one.
     */
    reviewRulePreview(body: ReviewRulePreviewBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/review/rule-preview", 200, body);
    }

    /** Every payee with its use count and newest date (decode with `decodePayees`). */
    payees(): Promise<unknown> {
        return this.getJson("/api/payees");
    }

    /** Every transaction tag name with its commonest values (decode with `decodeTags`). */
    tags(): Promise<unknown> {
        return this.getJson("/api/tags");
    }

    /**
     * Cheap capability probe for the write path: the engine registers the
     * mutating verbs (POST/PUT/PATCH/DELETE) on `/api/transactions` but not GET,
     * so a GET yields 405 (route present ⇒ editing available). A plain
     * hledger-web / SPA fallback has no such route ⇒ 404 (not available). Any
     * other reachable status still means the route exists, so we treat it as
     * available; an unreachable server rejects (the caller degrades to no-edit).
     */
    async probeEditing(): Promise<boolean> {
        const url = `${this.baseUrl}/api/transactions`;
        return withDeadline(`GET ${url}`, this.timeoutMs, this.signal, async (signal) => {
            let response: Response;
            try {
                response = await fetch(url, {method: "GET", headers: authHeaders({Accept: "application/json"}), cache: "no-store", signal});
            } catch (cause) {
                throw new ApiUnreachableError(`Cannot reach the Ledgeline engine at ${this.baseUrl} (network or CORS failure)`, {cause});
            }
            return response.status !== 404;
        });
    }

    // -----------------------------------------------------------------------
    // New Transactions import flow. Every route here is registered ABOVE the
    // bearer-token layer's sibling routes and answers `Cache-Control: no-store`;
    // none of it derives from the journal snapshot, so none of it is ETagged.
    // -----------------------------------------------------------------------

    /** What the screen may offer at all: hledger's version, the formats, the journal targets. */
    importCapabilities(): Promise<unknown> {
        return this.getJson("/api/import/capabilities");
    }

    /**
     * Upload one statement file for conversion, preview and candidate scoring.
     *
     * `filename` must already be a BARE name — `importModel.headerFilename` is
     * what makes it one. The engine sanitises it again (it has to; a client is
     * not a check), and uses it only for format detection and the destination
     * default.
     *
     * `statement` picks one account of an upload that holds several (an index
     * into the stage response's own `statements`); omitted, the first.
     */
    stageImport(filename: string, bytes: ArrayBuffer | Uint8Array, statement?: number): Promise<unknown> {
        return this.upload("/api/import/stage", filename, bytes, statement === undefined ? {} : {"X-Ledgeline-Statement": String(statement)});
    }

    /** Proposed transactions + balance reconciliation. `ok:false` is a 200 with hledger's stderr. */
    importDryRun(body: ImportRunBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/dry-run", 200, body);
    }

    /**
     * The rules files under `stageId`, as they are now (decode with
     * `decodeRulesRevision`): `rulesRevision` to compare with the dry run's
     * own, for the rules file a dry run of that stage read (null when none
     * read `rulesId`, or no `rulesId` was sent), and `candidatesRevision` to
     * compare with the candidate cards' own. No hledger runs for either.
     */
    importRulesRevision(body: {readonly stageId: string; readonly rulesId?: string}): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/rules-revision", 200, body);
    }

    /**
     * The candidate cards of `stageId` ranked again against the rules files as
     * they are now (decode with `decodeCandidatesRefresh`). With `since`, nothing
     * is ranked while that revision is still current, and `candidates` is null.
     */
    importCandidates(body: {readonly stageId: string; readonly since?: string}): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/candidates", 200, body);
    }

    /**
     * How a candidate rule would change THIS import (the live check; decode
     * with `decodeRulePreview`). `ok:false` is a 200 with hledger's stderr. Pass
     * an AbortSignal in the constructor's options to cancel a superseded one.
     */
    importRulePreview(body: ImportRulePreviewBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/rule-preview", 200, body);
    }

    /** Write the CSV, run the real import, report ordering. */
    importCommit(body: ImportCommitBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/commit", 200, body, {422: (message) => new IntoReconciledError(message)});
    }

    /**
     * Write the converted CSV and nothing else — the path taken when no rules
     * file fits the statement.
     *
     * Its own route rather than a commit with null handles: converting a file
     * nobody has rules for is still worth keeping, and none of the import
     * machinery (rules file, journal, dry-run, assertion) applies to it.
     */
    importSaveCsv(body: ImportSaveCsvBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/save-csv", 200, body);
    }

    /** The confirmed format-preserving re-sort, offered only after a commit reported `inOrder:false`. */
    importSort(journalId: string): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/sort", 200, {journalId});
    }

    /**
     * What a staged whole-book export holds, with the answers so far (decode
     * with `decodeQbPreview`). Writes nothing, and can be asked again.
     * `stageId` never contains a slash (see `StageId::parse`).
     */
    qbJournalPreview(stageId: string, body: QbPreviewBody): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/import/qb-journal/${encodeURIComponent(stageId)}/preview`, 200, body);
    }

    /** A few entries that use one of the export's names (decode with `decodeSourceExamples`). */
    qbJournalExamples(stageId: string, name: string): Promise<unknown> {
        return this.getJson(`/api/import/qb-journal/${encodeURIComponent(stageId)}/examples?name=${encodeURIComponent(name)}`);
    }

    /** The records that can't be read, from `offset` (decode with `decodeQbProblemPage`). */
    qbJournalProblems(stageId: string, offset: number): Promise<unknown> {
        return this.getJson(`/api/import/qb-journal/${encodeURIComponent(stageId)}/problems?offset=${offset}`);
    }

    /** Read a staged export's file again, after the user corrected it. The stage keeps its id. 400 leaves it as it was. */
    qbJournalReread(stageId: string, filename: string, bytes: ArrayBuffer | Uint8Array): Promise<unknown> {
        return this.upload(`/api/import/qb-journal/${encodeURIComponent(stageId)}`, filename, bytes, {}, "PUT");
    }

    /** The entries a staged export would write, as review cards. → 200 `{total, entries}`; 400 while any account is unmapped. */
    qbJournalEntries(stageId: string, body: QbEntriesBody): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/import/qb-journal/${encodeURIComponent(stageId)}/entries`, 200, body);
    }

    /** What the entries imported before are missing of a staged export (decode with `decodeFoundPage`). */
    qbJournalDetails(stageId: string, body: QbDetailsBody): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/import/qb-journal/${encodeURIComponent(stageId)}/details`, 200, body);
    }

    /** The new entries of a staged export that look like ones held already (decode with `decodeSimilarPage`). */
    qbJournalSimilar(stageId: string, body: Omit<QbDetailsBody, "kept">): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/import/qb-journal/${encodeURIComponent(stageId)}/similar`, 200, body);
    }

    /**
     * Hold QuickBooks' Account List report (a workbook or a CSV) with a
     * staged export, replacing any held before. → 200 `{fileName, accounts}`;
     * 400 when the file is not an Account List.
     */
    qbJournalAccountList(stageId: string, filename: string, bytes: ArrayBuffer | Uint8Array): Promise<unknown> {
        return this.upload(`/api/import/qb-journal/${encodeURIComponent(stageId)}/account-list`, filename, bytes);
    }

    /** Let go of the Account List held with a staged export. */
    qbJournalRemoveAccountList(stageId: string): Promise<unknown> {
        return this.mutate<unknown>("DELETE", `/api/import/qb-journal/${encodeURIComponent(stageId)}/account-list`, 200);
    }

    /**
     * Write every account-resolved QuickBooks transaction. → 200 (decode with
     * `decodeQbCommitResult`); 400 naming every still-unmapped account when any
     * remain, refusing to write anything.
     */
    qbJournalCommit(body: QbJournalCommitBody): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/qb-journal/commit", 200, body, {422: (message) => new IntoReconciledError(message)});
    }

    /**
     * Install the journal's aliases into an `hledger.conf` beside it, so a
     * terminal `hledger import` maps the same accounts this screen does.
     *
     * **The body carries a revision and nothing else.** WHAT to write is
     * recomputed by the engine from the journal's own `alias` directives; a body
     * carrying the lines would make this a write-arbitrary-text primitive aimed
     * at a file hledger reads options out of. 409 when the config changed
     * underneath the page.
     */
    writeHledgerConf(revision: string): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/import/hledger-conf", 200, {revision});
    }

    /** The preferences store (the resolved hledger path). */
    getPrefs(): Promise<unknown> {
        return this.getJson("/api/prefs");
    }

    /** Replace the whole preferences blob. A bad `hledgerPath` is a 400, not a stored-and-fails-later. */
    putPrefs(body: PrefsBody): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/prefs", 200, body);
    }

    /**
     * The SPA's view state for the open journal (decode with
     * `decodeUiPrefsState`): every preference's effective value — the
     * ledger's `ledgeline.toml`, over `ui-prefs.toml`, over the defaults —
     * and where they are kept.
     */
    getUiPrefs(): Promise<unknown> {
        return this.getJson("/api/ui-prefs");
    }

    /**
     * Save just these keys (the engine writes only them); answers as
     * `getUiPrefs`. A bad value is a `ValidationError`; a `ledgeline.toml` the
     * engine will not overwrite is a `ConflictError`.
     */
    patchUiPrefs(patch: Record<string, unknown>): Promise<unknown> {
        return this.mutate<unknown>("PATCH", "/api/ui-prefs", 200, patch);
    }

    /**
     * `patchUiPrefs` for a page that is going away: `keepalive`, so the request
     * outlives the document (pagehide, a reload, a closed tab), and
     * fire-and-forget, because nothing is left to read the answer.
     */
    patchUiPrefsOnUnload(patch: Record<string, unknown>): void {
        this.sendOnUnload("PATCH", "/api/ui-prefs", patch);
    }

    /** `PUT /api/reconcile/draft` for a page that is going away, as {@link patchUiPrefsOnUnload}. */
    reconcileDraftOnUnload(draft: unknown): void {
        this.sendOnUnload("PUT", "/api/reconcile/draft", draft);
    }

    private sendOnUnload(method: string, route: string, body: unknown): void {
        const headers = authHeaders({Accept: "application/json", "Content-Type": "application/json"});
        void fetch(`${this.baseUrl}${route}`, {method, headers, body: JSON.stringify(body), cache: "no-store", keepalive: true}).catch(() => {
            // The page is gone; there is no one to tell.
        });
    }

    /**
     * Keep `key` for the open ledger only (`pinned: true`: its current value
     * is written into the ledger's `ledgeline.toml`, created if need be), or
     * stop (`false`: the key is removed; the file stays). Answers as
     * `getUiPrefs`, with `localKeys` showing the pin. A key that cannot be
     * pinned is a `ValidationError`; browser storage, no ledger file open, or
     * a `ledgeline.toml` the engine will not write is a `ConflictError`.
     */
    pinUiPref(key: PinnableUiPrefKey, pinned: boolean): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/ui-prefs/pin", 200, {key, pinned});
    }

    // -----------------------------------------------------------------------
    // Bank sync. Decode with `#lib/sync/decode`.
    // Every write may answer 422 `{problem}` → `SyncProblemError`.
    // -----------------------------------------------------------------------

    /** `GET /api/sync/status` → `WireSyncStatus`. A 404 (an engine without sync) is `NativeApiUnavailableError`. */
    syncStatus(): Promise<unknown> {
        return this.getJson("/api/sync/status");
    }

    /** Claim a setup token: → `{connectionId, accounts}`. */
    syncConnect(setupToken: string, name?: string): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/connect", name === undefined ? {setupToken} : {setupToken, name});
    }

    /** Replace a connection's token, keeping its id and links: → `{connectionId, accounts}`. */
    syncReplaceToken(connectionId: string, setupToken: string): Promise<unknown> {
        return this.syncWrite("POST", `/api/sync/connections/${encodeURIComponent(connectionId)}/token`, {setupToken});
    }

    /** A balances-only fetch of the connection's accounts (counts against the quota): → `{accounts}`. */
    syncConnectionAccounts(connectionId: string): Promise<unknown> {
        return this.getJson(`/api/sync/connections/${encodeURIComponent(connectionId)}/accounts`);
    }

    /** Remove the keychain item and the `[[sync.connection]]` entry (links stay): → `WireSyncStatus`. */
    syncDisconnect(connectionId: string): Promise<unknown> {
        return this.syncWrite("DELETE", `/api/sync/connections/${encodeURIComponent(connectionId)}`);
    }

    /** The redacted diagnostic report, as plain text. */
    async syncDiagnostics(connectionId: string): Promise<string> {
        const url = `${this.baseUrl}/api/sync/connections/${encodeURIComponent(connectionId)}/diagnostics`;
        return withDeadline(`GET ${url}`, this.timeoutMs, this.signal, async (signal) => {
            let response: Response;
            try {
                response = await fetch(url, {headers: authHeaders({Accept: "text/plain"}), cache: "no-store", signal});
            } catch (cause) {
                throw new ApiUnreachableError(`Cannot reach the Ledgeline engine at ${this.baseUrl} (network or CORS failure)`, {cause});
            }
            if (response.status === 404) throw new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE);
            const text = await response.text();
            if (!response.ok) throw unmappedFailure(response.status, usableErrorBody(text), `GET ${url} responded ${response.status}`);
            return text;
        });
    }

    /** What sharing a manual rules file's categories would move: → `WireSharePreview`. Writes nothing. */
    syncSharePreview(manualRulesId: string, journalAccount: string): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/share/preview", {manualRulesId, journalAccount});
    }

    /** Dry-run the wizard's links: → `{accounts: WireLinkPreview[]}`. Writes nothing. */
    syncLinkPreview(links: readonly WireLinkRequest[]): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/link/preview", {links});
    }

    /** Write the links (rules, shares, `[sync]`, declarations, opening balances) and run the first sync: → `WireSyncRun`. */
    syncLink(links: readonly WireLinkRequest[]): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/link", {links});
    }

    /** Sync now — everything, one connection, or one account: → `WireSyncRun`. */
    syncNow(target: {connectionId?: string; accountKey?: string} = {}): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/now", target);
    }

    /** Change a linked account's mapping: → `WireSyncStatus`. */
    syncPatchAccount(key: string, patch: WireAccountPatch): Promise<unknown> {
        return this.syncWrite("PATCH", `/api/sync/accounts/${encodeURIComponent(key)}`, patch);
    }

    /** Stop syncing an account (its history stays): → `WireSyncStatus`. */
    syncStopAccount(key: string): Promise<unknown> {
        return this.syncWrite("DELETE", `/api/sync/accounts/${encodeURIComponent(key)}`);
    }

    /** Resolve a held row: import it anyway, or mark it a duplicate of the existing transaction: → `WireSyncStatus`. */
    syncResolveHeld(key: string, heldId: string, action: "import" | "duplicate"): Promise<unknown> {
        return this.syncWrite("POST", `/api/sync/held/${encodeURIComponent(key)}/${encodeURIComponent(heldId)}`, {action});
    }

    /** The journal's manually imported accounts: → `{accounts: WireManualAccount[]}`. */
    syncManual(): Promise<unknown> {
        return this.getJson("/api/sync/manual");
    }

    /** Save one manual account's download link and nudge: → `{accounts: WireManualAccount[]}`. */
    syncPutManual(body: WireManualUpdate): Promise<unknown> {
        return this.syncWrite("PUT", "/api/sync/manual", body);
    }

    /** Add a fetcher or a watched folder: → `WireSourceStatus` (its id is a slug of the label). */
    syncCreateSource(body: WireSourceCreate): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/sources", body);
    }

    /** Change a source: → `WireSourceStatus`. */
    syncPatchSource(id: string, patch: WireSourcePatch): Promise<unknown> {
        return this.syncWrite("PATCH", `/api/sync/sources/${encodeURIComponent(id)}`, patch);
    }

    /** Remove a source's definition (its files and what it imported stay). */
    syncDeleteSource(id: string): Promise<unknown> {
        return this.syncWrite("DELETE", `/api/sync/sources/${encodeURIComponent(id)}`);
    }

    /** Run one source now: → `WireSourceStatus`. */
    syncRunSource(id: string): Promise<unknown> {
        return this.syncWrite("POST", `/api/sync/sources/${encodeURIComponent(id)}/run`);
    }

    /** Books-relative files a source picker may suggest. */
    syncSourceFiles(kind: SourceFileKind): Promise<unknown> {
        return this.getJson(`/api/sync/sources/files?kind=${encodeURIComponent(kind)}`);
    }

    /** Allow a fetcher on this device (stored per device): → `WireSourceStatus`. 409 when the recipe changed since it was shown. */
    syncApproveSource(id: string, body: WireSourceApprove): Promise<unknown> {
        return this.syncWrite("POST", `/api/sync/sources/${encodeURIComponent(id)}/approve`, body);
    }

    /** Turn on the `dedup uid` line a fetcher's rules have commented out: → `WireSourceStatus`. 409 when the rules changed since. */
    syncUseSourceIds(id: string, body: WireSourceUseIds): Promise<unknown> {
        return this.syncWrite("POST", `/api/sync/sources/${encodeURIComponent(id)}/use-ids`, body);
    }

    /** Hide or bring back a "Not set up on this device" notice (stored per device). */
    syncDismiss(body: WireDismiss): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/dismiss", body);
    }

    /** Write the bundled Apple receipts rules file at `path` (books-relative) unless one is there. */
    syncAppleRules(path: string): Promise<unknown> {
        return this.syncWrite("POST", "/api/sync/sources/apple-rules", {path});
    }

    // -----------------------------------------------------------------------
    // Assistant. Decode with `#ui/assistant/decode`. Errors are the
    // engine's plain-text sentences: 400 → `ValidationError` (names the bad
    // field), 404 → `NotFoundError`, 409 → `ConflictError`, 503 (the model
    // server isn't answering) → `ApiUnreachableError`.
    // -----------------------------------------------------------------------

    /** `GET /api/ai/status`. A 404 (a build without the assistant) is `NativeApiUnavailableError`. */
    aiStatus(): Promise<unknown> {
        return this.getJson("/api/ai/status");
    }

    /** `GET /api/ai/config`: every profile, never a key. */
    aiConfig(): Promise<unknown> {
        return this.getJson("/api/ai/config");
    }

    /** Add or replace a profile: → config. `acknowledgeAccess` repeats a hosted profile's raised tier, after the disclaimer. */
    aiPutProfile(id: string, profile: AiProfileInput, acknowledgeAccess?: "read" | "propose"): Promise<unknown> {
        const body = acknowledgeAccess === undefined ? {profile} : {profile, acknowledgeAccess};
        return this.mutate<unknown>("PUT", `/api/ai/profiles/${encodeURIComponent(id)}`, 200, body);
    }

    /** Remove a profile and its key: → config. */
    aiDeleteProfile(id: string): Promise<unknown> {
        return this.mutate<unknown>("DELETE", `/api/ai/profiles/${encodeURIComponent(id)}`, 200);
    }

    /** Keep a profile's API key in the keychain: → config. The key is never sent back. */
    aiPutKey(id: string, key: string): Promise<unknown> {
        return this.mutate<unknown>("PUT", `/api/ai/profiles/${encodeURIComponent(id)}/key`, 200, {key});
    }

    /** Forget a profile's API key: → config. */
    aiDeleteKey(id: string): Promise<unknown> {
        return this.mutate<unknown>("DELETE", `/api/ai/profiles/${encodeURIComponent(id)}/key`, 200);
    }

    /** Ask a profile's server what it serves: → `WireDiscovery`. */
    aiCheckProfile(id: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/ai/profiles/${encodeURIComponent(id)}/check`, 200);
    }

    /** Ask a server what it serves while its profile is being edited (nothing saved): → `WireDiscovery`. */
    aiDiscover(input: AiDiscoverInput): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/ai/discover", 200, input);
    }

    /** Which profile books use by default (`null`: none): → config. */
    aiSetDefault(id: string | null): Promise<unknown> {
        return this.mutate<unknown>("PUT", "/api/ai/default", 200, {id});
    }

    /** Start a conversation on `profile` (an id), or the active profile: → `WireSession`. */
    aiOpenSession(profile?: string): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/ai/sessions", 200, profile === undefined ? undefined : {profile});
    }

    /** Send a message; the turn runs in the background: → `{turn}`. */
    aiSendMessage(sessionId: string, text: string, attachments: readonly string[] = []): Promise<unknown> {
        const body = attachments.length === 0 ? {text} : {text, attachments};
        return this.mutate<unknown>("POST", `/api/ai/sessions/${encodeURIComponent(sessionId)}/messages`, 200, body);
    }

    /**
     * Add a file to a conversation: its raw bytes, its name in
     * the query. The engine extracts it locally and answers with exactly what
     * the model would read. An unreadable or unsupported file is a
     * `ValidationError` carrying the engine's sentence.
     */
    async aiAttach(sessionId: string, name: string, bytes: Blob | ArrayBuffer | Uint8Array): Promise<unknown> {
        const size = bytes instanceof Blob ? bytes.size : bytes.byteLength;
        if (size > MAX_ATTACHMENT_BYTES) throw new ValidationError(`That file is ${Math.round(size / (1024 * 1024))} MB; an attachment can be up to 20 MB.`);
        const headers = authHeaders({Accept: "application/json", "Content-Type": "application/octet-stream"});
        return this.send<unknown>(
            "POST",
            `/api/ai/sessions/${encodeURIComponent(sessionId)}/attachments${queryString({name})}`,
            200,
            headers,
            bytes as BodyInit,
            {
                413: (message) => new ValidationError(message || "That file is larger than the 20 MB an attachment can be."),
            }
        );
    }

    /**
     * Long-poll the session's events after `after`, waiting up to `waitMs`:
     * → `{events, next, busy}`. A gone session is `NotFoundError`, not a
     * missing engine. Construct the client with a timeout above `waitMs`.
     */
    aiEvents(sessionId: string, after: number, waitMs: number): Promise<unknown> {
        return this.getJson(
            `/api/ai/sessions/${encodeURIComponent(sessionId)}/events${queryString({after, wait: waitMs})}`,
            (message) => new NotFoundError(message || "That conversation has ended.")
        );
    }

    /** One page of a session's dataset: → `WireDataset`. A dataset the session no longer keeps is `NotFoundError`. */
    aiDataset(sessionId: string, datasetId: string, offset: number, limit: number): Promise<unknown> {
        return this.getJson(
            `/api/ai/sessions/${encodeURIComponent(sessionId)}/datasets/${encodeURIComponent(datasetId)}${queryString({offset, limit})}`,
            (message) => new NotFoundError(message || "That dataset is no longer kept.")
        );
    }

    /** A staged proposal: → `WireProposal`. */
    aiProposal(sessionId: string, proposalId: string): Promise<unknown> {
        return this.getJson(
            `/api/ai/sessions/${encodeURIComponent(sessionId)}/proposals/${encodeURIComponent(proposalId)}`,
            (message) => new NotFoundError(message || "That proposal is no longer kept.")
        );
    }

    /**
     * Approve a proposal: every staged edit (`edits` undefined), or a subset,
     * which the engine stages and checks again first. → applied, or restaged
     * when the books changed. 409 `ConflictError`: a check failed, it is no
     * longer open, or the assistant is still answering.
     */
    aiApprove(sessionId: string, proposalId: string, edits?: readonly number[]): Promise<unknown> {
        return this.mutate<unknown>("POST", `${proposalRoute(sessionId, proposalId)}/approve`, 200, edits === undefined ? {} : {edits});
    }

    /** Discard a proposal: → `WireProposal`. */
    aiDiscard(sessionId: string, proposalId: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `${proposalRoute(sessionId, proposalId)}/discard`, 200);
    }

    /** Send a proposal back for revision, starting a new turn: → `{turn}`. */
    aiSendBack(sessionId: string, proposalId: string, comment?: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `${proposalRoute(sessionId, proposalId)}/send-back`, 200, comment === undefined ? {} : {comment});
    }

    /** The open books' applied changesets, newest first (kept across restarts): → `{changesets, keep}`. */
    aiChangesets(): Promise<unknown> {
        return this.getJson("/api/ai/changesets");
    }

    /** Undo a changeset: → `{id, title, undone}`. 409 `ConflictError` names the files changed since. */
    aiUndo(changesetId: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/ai/changesets/${encodeURIComponent(changesetId)}/undo`, 200);
    }

    /** Saved reports, the open books' first: → `{recipes, max}`. */
    aiRecipes(): Promise<unknown> {
        return this.getJson("/api/ai/recipes");
    }

    /** Save a result view as a report: → the saved recipe. */
    aiSaveRecipe(body: {session: string; dataset: string; name: string; view: unknown}): Promise<unknown> {
        return this.mutate<unknown>("POST", "/api/ai/recipes", 200, body);
    }

    /** Rename a saved report: → `{recipes, max}`. */
    aiRenameRecipe(id: string, name: string): Promise<unknown> {
        return this.mutate<unknown>("PATCH", `/api/ai/recipes/${encodeURIComponent(id)}`, 200, {name});
    }

    /** Delete a saved report: → `{recipes, max}`. */
    aiDeleteRecipe(id: string): Promise<unknown> {
        return this.mutate<unknown>("DELETE", `/api/ai/recipes/${encodeURIComponent(id)}`, 200);
    }

    /** Run a saved report on today's books, no model: → `{id, name, session, datasets, view}`. 409 names missing accounts. */
    aiRunRecipe(id: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/ai/recipes/${encodeURIComponent(id)}/run`, 200);
    }

    /** Stop the running turn: → `{cancelled}`. */
    aiCancel(sessionId: string): Promise<unknown> {
        return this.mutate<unknown>("POST", `/api/ai/sessions/${encodeURIComponent(sessionId)}/cancel`, 200);
    }

    /** Close the conversation: → `{closed}`. */
    aiCloseSession(sessionId: string): Promise<unknown> {
        return this.mutate<unknown>("DELETE", `/api/ai/sessions/${encodeURIComponent(sessionId)}`, 200);
    }

    private syncWrite(method: string, route: string, body?: unknown): Promise<unknown> {
        return this.mutate<unknown>(method, route, 200, body, {422: syncProblemFrom});
    }

    /**
     * Issue a write request and map the response: JSON-decode the body on
     * `okStatus`, else translate the HTTP status into the edit error taxonomy
     * carrying the server's plain-text message.
     *
     * `extraStatuses` is forwarded to `send` for the one route whose body is not
     * a write at all (`runProjection`), where a 404 means the engine predates
     * the route rather than "that thing is gone".
     */
    private async mutate<T>(
        method: string,
        route: string,
        okStatus: number,
        body?: unknown,
        extraStatuses: Record<number, (message: string, raw: string) => Error> = {}
    ): Promise<T> {
        const headers = authHeaders(body === undefined ? {Accept: "application/json"} : {Accept: "application/json", "Content-Type": "application/json"});
        const answer = await this.send<T>(method, route, okStatus, headers, body === undefined ? undefined : JSON.stringify(body), extraStatuses);
        const undo = (answer as {undo?: UndoableChange | null} | null)?.undo ?? null;
        if (undo !== null) this.onUndoable?.(undo);
        return answer;
    }

    /**
     * Send raw bytes with the source filename in a header — the ONE upload
     * primitive, and the reason it cannot go through `mutate`.
     *
     * `mutate` sends `JSON.stringify(body)`; a workbook is not JSON and
     * base64-ing 16 MiB through one would cost a third again in transfer and a
     * decode step on both sides. So this is its own path, sharing `send`'s
     * status → error-taxonomy mapping so the two cannot drift.
     *
     * The size check is local courtesy only: the engine's `DefaultBodyLimit`
     * answers 413 and that is the actual enforcement, mapped below.
     */
    private async upload<T>(
        route: string,
        filename: string,
        bytes: ArrayBuffer | Uint8Array,
        extraHeaders: Record<string, string> = {},
        method: "POST" | "PUT" = "POST"
    ): Promise<T> {
        const size = bytes.byteLength;
        if (size > MAX_UPLOAD_BYTES) {
            throw new ValidationError(`That file is ${Math.round(size / (1024 * 1024))} MB; Ledgeline accepts up to ${MAX_UPLOAD_BYTES / (1024 * 1024)} MB.`);
        }
        if (size === 0) throw new ValidationError("That file is empty.");
        const headers = authHeaders({
            Accept: "application/json",
            "Content-Type": "application/octet-stream",
            "X-Ledgeline-Filename": filename,
            ...extraHeaders,
        });
        // A Uint8Array view is passed through as-is: BodyInit accepts it, and
        // copying to an ArrayBuffer would double the peak memory for a 16 MiB file.
        return this.send<T>(method, route, 200, headers, bytes as BodyInit, {
            // 413 only reaches this route, and "your file is too big" is a
            // refusal the user can act on — the generic branch would report it
            // as an unreachable engine.
            413: (message) => new ValidationError(message || `That file is larger than the ${MAX_UPLOAD_BYTES / (1024 * 1024)} MB Ledgeline accepts.`),
        });
    }

    /**
     * The one fetch + status-mapping path both `mutate` and `upload` use.
     *
     * `extraStatuses` lets a caller name a status only its own route can produce
     * (413 for the upload) without every other caller inheriting a message that
     * makes no sense for it.
     */
    private async send<T>(
        method: string,
        route: string,
        okStatus: number,
        headers: Record<string, string>,
        body: BodyInit | undefined,
        extraStatuses: Record<number, (message: string, raw: string) => Error> = {}
    ): Promise<T> {
        const url = `${this.baseUrl}${route}`;
        return withDeadline(`${method} ${url}`, this.timeoutMs, this.signal, async (signal) => {
            let response: Response;
            try {
                response = await fetch(url, {method, headers, body, cache: "no-store", signal});
            } catch (cause) {
                throw new ApiUnreachableError(`Cannot reach the Ledgeline engine at ${this.baseUrl} (network or CORS failure)`, {cause});
            }
            const text = await response.text();
            if (response.status === okStatus) {
                try {
                    return JSON.parse(text) as T;
                } catch (cause) {
                    // Expected status but an unparseable body — a non-engine server answering the route.
                    throw new NativeApiUnavailableError(NATIVE_UNAVAILABLE_MESSAGE, {cause});
                }
            }
            // The read path's guards (`usableErrorBody`), applied to the write
            // path too: a POST through a misbehaving proxy answers with an HTML
            // document or a whole error page, and either one used to land raw
            // in the edit-failure toast. Guarded to "", every branch below
            // falls back to its own sentence — the status line for the
            // unmapped default.
            const message = usableErrorBody(text);
            const extra = extraStatuses[response.status];
            if (extra !== undefined) throw extra(message, text);
            switch (response.status) {
                case 400:
                    // A projection run's Commodities choice is refused the way
                    // a report's is, and kept usable the same way.
                    throw namedRefusal(response, message) ?? new ValidationError(message || "The transaction is invalid.");
                case 404:
                    throw new NotFoundError(message || "That transaction no longer exists — refresh the journal.");
                case 409:
                    throw new ConflictError(message || "The journal changed on disk — refresh and try again.");
                case 501:
                    throw new NativeApiUnavailableError(message || "Editing is not enabled on this server.");
                default:
                    // Every unmapped status still carries the engine's own
                    // plain-text body, and on a 500 that body is the only thing
                    // that tells a user whether their file was touched (the
                    // engine's write path is ordered so that every check
                    // precedes the single atomic write, and says so: "nothing
                    // was written"). Replacing it with "responded 500 Internal
                    // Server Error" throws the one actionable half away.
                    throw unmappedFailure(response.status, message, `${method} ${url} responded ${response.status} ${response.statusText}`);
            }
        });
    }
}
