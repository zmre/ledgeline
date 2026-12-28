// Bank sync wire shapes, mirroring the engine's sync wire shapes
// field for field. camelCase JSON; times are epoch SECONDS; dates
// are ISO `YYYY-MM-DD`; money is decimal TEXT, never a JS number.
//
// Pure types, no imports: the store, the helpers, the fixtures and the
// components all name these, and the server (WP-S, `sync/wire.rs`) owns the
// same list. A field added here without a note under "Deviations" in the
// contract is a field the server will never send.

export type Who = "bank" | "simplefin" | "ledgeline" | "network" | "setup";
export type Severity = "info" | "warning" | "error";
export type ProblemCode =
    | "con-auth"
    | "act-failed"
    | "revoked"
    | "payment"
    | "quota"
    | "network"
    | "edge-blocked"
    | "token-used"
    | "stale"
    | "hledger"
    | "rules"
    | "held"
    | "balance"
    | "target"
    | "not-connected"
    | "elsewhere"
    | "setup"
    | "other";

export type ProblemActionKind =
    "open-url" | "reconnect" | "retry" | "edit-rules" | "review-held" | "choose-file" | "connect" | "set-hledger" | "show-balance" | "recheck";

export interface WireProblemAction {
    kind: ProblemActionKind;
    label: string;
    /** For `open-url`. */
    url?: string;
    /** What the action is about: a rules id, an account key, a connection id. */
    ref?: string;
}

export interface WireProblem {
    code: ProblemCode;
    severity: Severity;
    who: Who;
    /** A plain sentence, ready to show. */
    message: string;
    since: number | null;
    /** "Data stops at Nov 11" — the ISO date the data stops at. */
    dataThrough: string | null;
    action: WireProblemAction | null;
    /** "I've fixed it". */
    secondary: null | {kind: "recheck"; label: string};
    /** Raw code + server message, sanitized. */
    detail: string | null;
    /** e.g. "con-auth" → docs/imports/bank-sync.md#con-auth */
    docAnchor: string;
}

/** `elsewhere`: linked in the shared `ledgeline.toml` but never connected on this computer; another computer syncs it. */
export type ConnectionState = "ok" | "syncing" | "attention" | "broken" | "not-connected" | "elsewhere";

/** Which app holds a claim; a name this version doesn't know reads as `unknown`. */
export type ClaimApp = "ledgeline" | "reporter" | "cli" | "unknown";

/**
 * Another device (or Ledgeline Reporter on this one) is running this
 * connection or source right now, per the books' shared device files. A
 * normal state, shown quietly, never a problem.
 */
export interface WireElsewhere {
    app: ClaimApp;
    /** When its claim started, epoch seconds. */
    since: number;
}

export interface WireQuota {
    autoMax: number;
    manualWarn: number;
    manualMax: number;
}

export interface WireConnection {
    id: string;
    name: string;
    kind: "simplefin";
    host: string | null;
    /** The keychain item is present on this machine. */
    connected: boolean;
    state: ConnectionState;
    lastAttempt: number | null;
    lastSuccess: number | null;
    requestsToday: number;
    quota: WireQuota;
    /** https://beta-bridge.simplefin.org/ for the Bridge, else https://<host>/ */
    manageUrl: string;
    problems: WireProblem[];
    /**
     * This device has no access key for it, while the books' settings link it:
     * someone else (a spouse, a bookkeeper) syncs it. A normal state, never a problem.
     */
    notOnThisDevice?: boolean;
    /** The "Not set up on this device" notice was dismissed here (a per-device preference). */
    dismissed?: boolean;
    /** Running on another device right now. */
    syncingElsewhere?: WireElsewhere;
}

export type RunOutcome = "added" | "nothing-new" | "failed" | "skipped";

export interface WireHistoryEntry {
    at: number;
    outcome: RunOutcome;
    added: number;
    held: number;
}

export interface WireHeld {
    heldId: string;
    date: string;
    amount: string;
    payee: string;
    existing: {index: number; date: string; description: string; amount: string};
}

export interface WireLinkedAccount {
    key: string;
    connectionId: string;
    remoteId: string;
    label: string;
    org: string | null;
    journalAccount: string;
    target: string;
    rules: string;
    categories: string | null;
    startDate: string;
    balanceSign: 1 | -1;
    enabled: boolean;
    lastSuccess: number | null;
    dataThrough: string | null;
    lastAdded: number;
    bankBalance: {amount: string; date: string} | null;
    ledgerBalance: string | null;
    /** Null when equal or unknown. */
    balanceDiff: string | null;
    held: WireHeld[];
    history: WireHistoryEntry[];
    problems: WireProblem[];
    /** Rules files that read the sync CSV (`fits`), plus other `*.sync.*` files, for the drawer's Change… picker. */
    rulesChoices: WireRulesChoice[];
}

/** A sync rules file the link form or the drawer may offer. */
export interface WireRulesChoice {
    id: string;
    /** Reads the sync CSV. */
    fits: boolean;
    /** The journal account it posts to, when it says. */
    account1: string | null;
}

export type NewAccountType = "A" | "L" | "C";

export interface WireRemoteSuggestion {
    journalAccount: string | null;
    score: number;
    ledgerBalance: string | null;
    signFlipped: boolean;
    startDate: string;
    target: string | null;
    /** e.g. "assets:bank:ally:savings" */
    newAccountName: string;
    newAccountType: NewAccountType;
    /** Existing sync-shaped files, every account's. */
    syncRules: WireRulesChoice[];
    /** A manual file covering the account. */
    manualRules: {id: string; ruleCount: number} | null;
}

export interface WireRemoteAccount {
    connectionId: string;
    remoteId: string;
    label: string;
    org: string | null;
    balance: string;
    balanceDate: string | null;
    currency: string;
    /** Earliest transaction date seen in the fetch. */
    oldestAvailable: string | null;
    suggestion: WireRemoteSuggestion;
}

export interface WireSyncStatus {
    autoSync: boolean;
    available: boolean;
    unavailableReason: string | null;
    running: boolean;
    lastRun: number | null;
    nextAuto: number | null;
    connections: WireConnection[];
    accounts: WireLinkedAccount[];
    unlinked: WireRemoteAccount[];
    problemCount: {warning: number; error: number};
    /** Fetchers and watched folders, run after the bank links. An engine that predates them sends none. */
    sources: WireSourceStatus[];
}

export type WireLinkRules = {mode: "new"; name: string} | {mode: "existing"; id: string};

export interface WireLinkRequest {
    connectionId: string;
    remoteId: string;
    label: string;
    journalAccount: string;
    newAccount: null | {type: NewAccountType; openingBalance: string; openingDate: string};
    startDate: string;
    target: string;
    balanceSign: 1 | -1;
    rules: WireLinkRules;
    /** Run the categories refactor first. */
    share: null | {manualRulesId: string};
}

export interface WireLinkPreview {
    remoteId: string;
    ok: boolean;
    error: WireProblem | null;
    new: number;
    already: number;
    held: number;
    uncategorized: number;
    droppedBeforeStart: number;
    /** Proposed journal text. */
    entries: string;
}

export interface WireSharePreview {
    manualRulesId: string;
    categoriesId: string;
    moved: number;
    kept: {header: string; reason: string}[];
    /** Unified diffs. */
    diffs: {manual: string; categories: string};
    /** The `hledger print` before/after check. */
    identical: boolean;
    differences: string | null;
}

export interface WireRunAccount {
    key: string;
    label: string;
    added: number;
    held: number;
    already: number;
    outcome: RunOutcome;
    problem: WireProblem | null;
    /**
     * New rows that landed on the fallback account. REQUESTED of WP-S (see the
     * contract's Deviations): optional until the server sends it, and the
     * toast falls back to `added` without it.
     */
    uncategorized?: number;
}

export interface WireSyncRun {
    ok: boolean;
    requestsToday: number;
    quotaWarning: boolean;
    accounts: WireRunAccount[];
    problems: WireProblem[];
    /** Connections and sources this run left because another device was running them. Absent when none. */
    syncingElsewhere?: WireUnitElsewhere[];
}

/** One connection or source a run left to another device. */
export interface WireUnitElsewhere extends WireElsewhere {
    kind: "connection" | "source";
    id: string;
}

export interface WireManualAccount {
    account: string;
    lastTransaction: string | null;
    lastImport: string | null;
    downloadUrl: string | null;
    nudge: boolean;
    /** nudge && > 35 days. */
    stale: boolean;
}

/** `POST /api/sync/connect` and `/connections/{id}/token` → 200. */
export interface WireConnectResult {
    connectionId: string;
    accounts: WireRemoteAccount[];
}

/** `PATCH /api/sync/accounts/{key}`: any subset. */
export interface WireAccountPatch {
    journalAccount?: string;
    target?: string;
    rules?: string;
    startDate?: string;
    balanceSign?: 1 | -1;
    enabled?: boolean;
}

/** `PUT /api/sync/manual`. */
export interface WireManualUpdate {
    account: string;
    downloadUrl?: string | null;
    nudge: boolean;
}

// ---------------------------------------------------------------------------
// Sources: imports that run beside the bank links — a fetcher recipe, or a
// watched folder of CSV files or Apple receipt emails. Every path is relative
// to the books folder; the server resolves and guards them.
// ---------------------------------------------------------------------------

export type SourceKind = "fetcher" | "csv" | "apple-email";

/**
 * `notOnThisDevice`: the keychain profile isn't on this device — a normal state
 * for shared books, never an error. `needsApproval`: the fetcher was added (or
 * its recipe changed) elsewhere and this device hasn't allowed it to run — also
 * a state, not an error. `needsLogin`: the profile is here, but was rejected.
 */
export type SourceProblemCode = "needsLogin" | "notOnThisDevice" | "needsApproval" | "missingFile" | "outsideFolder" | "error";

export interface WireSourceProblem {
    code: SourceProblemCode;
    message: string;
    /** For `needsLogin` / `notOnThisDevice`: what to run to sign in, e.g. `ledgeline-fetcher auth add …`. */
    hint?: string;
    /** `needsApproval`: the hosts the recipe contacts, as far as they are known before it runs. */
    hosts?: string[];
    /** `needsApproval`: what "Allow on this device" approves; sent back so a recipe that changed since is refused. */
    fingerprint?: string;
}

export interface WireSourceResult {
    imported: number;
    files: number;
    warnings: string[];
}

export interface WireSourceStatus {
    id: string;
    kind: SourceKind;
    label: string;
    /** fetcher: the books-relative `.largs` recipe. */
    recipe?: string;
    /** csv / apple-email: a books-relative glob or folder. */
    watch?: string;
    rules: string;
    target: string;
    enabled: boolean;
    /** ISO timestamp of the last run. */
    lastRun?: string;
    lastResult?: WireSourceResult;
    problem?: WireSourceProblem;
    /** The "Not set up on this device" notice was dismissed here (a per-device preference). */
    dismissed?: boolean;
    /** Running on another device right now. */
    syncingElsewhere?: WireElsewhere;
    /** A fetcher whose rules go by date and have a `dedup uid` line commented out. */
    idOffer?: WireIdOffer;
}

export interface WireIdOffer {
    /** The line as it would be, e.g. `dedup uid %id`. */
    line: string;
    /** The rules file as it was read; sent back so one that changed since is refused. */
    revision: string;
}

/** `POST /api/sync/sources`. The id is the server's (a slug of the label). */
export interface WireSourceCreate {
    kind: SourceKind;
    label: string;
    recipe?: string;
    watch?: string;
    rules: string;
    target: string;
    enabled?: boolean;
}

/** `PATCH /api/sync/sources/{id}`: any subset. */
export type WireSourcePatch = Partial<WireSourceCreate>;

/** `GET /api/sync/sources/files?kind=…`: what the pickers suggest. */
export type SourceFileKind = "largs" | "rules" | "csv" | "eml";

/** `POST /api/sync/sources/{id}/approve`: allow a fetcher on this device, as it was shown. */
export interface WireSourceApprove {
    fingerprint: string;
}

/** `POST /api/sync/sources/{id}/use-ids`: turn on the line `idOffer` names. */
export interface WireSourceUseIds {
    revision: string;
}

/** `POST /api/sync/dismiss`: hide (or bring back) a "Not set up on this device" notice, on this device only. */
export interface WireDismiss {
    kind: "connection" | "source";
    id: string;
    dismissed: boolean;
}
