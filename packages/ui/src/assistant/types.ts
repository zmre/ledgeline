import type {Dec} from "#ui/money/dec.js";

// The assistant's wire shapes (plan 49, `crates/ledgeline-assistant/src/api.rs`).
// Decoded by `./decode`; everything above that line works with these.

export const PROVIDER_KINDS = ["openai-compatible", "ollama", "openai", "anthropic", "gemini", "openrouter"] as const;
export type ProviderKind = (typeof PROVIDER_KINDS)[number];

export const TIERS = ["help", "read", "propose"] as const;
/** How much of the books a profile's model may see (§4.2). Ordered: each tier includes the one before. */
export type Tier = (typeof TIERS)[number];

export const NETWORKS = ["local", "hosted"] as const;
export type Network = (typeof NETWORKS)[number];

export interface WireCapabilities {
    tools: boolean;
    vision: boolean;
    /** Tokens, when the server says. */
    contextWindow: number | null;
}

/** A profile as the engine shows it. Never the key: `hasKey` says whether one is kept. */
export interface WireProfile {
    id: string;
    name: string;
    kind: ProviderKind;
    url: string;
    model: string;
    access: Tier;
    network: Network;
    markedLocal: boolean;
    hasKey: boolean;
    needsKey: boolean;
    /** Tool rounds per answer (0–50); 0 means no tools: plain chat from the model's own knowledge. */
    maxToolRounds: number;
    /** What the last check found, this engine session. */
    capabilities: WireCapabilities | null;
}

/** `GET /api/ai/status`: drives whether the assistant exists anywhere outside Settings (A1). */
export interface WireAiStatus {
    /** This build has the assistant at all. */
    built: boolean;
    /** A profile is configured and these books don't turn it off. */
    enabled: boolean;
    configured: boolean;
    disabledForLedger: boolean;
    /** Where new chats start: the books' pick, the default, or the only profile. */
    profile: WireProfile | null;
    /** Every profile a chat may be started on (empty while the assistant is off). */
    profiles: WireProfile[];
}

/** `GET /api/ai/config` and the answer to every Settings write. */
export interface WireAiConfig {
    profiles: WireProfile[];
    default: string | null;
    /** The profile the open books use, after the ledger's override. */
    active: string | null;
    ledgerProfile: string | null;
    disabledForLedger: boolean;
    issues: string[];
    /** Whether API keys can be kept on this machine. */
    keychain: boolean;
}

/** `POST /api/ai/profiles/{id}/check`. */
export interface WireDiscovery {
    reachable: boolean;
    /** Whether the server was asked at all (hosted kinds are not). */
    checked: boolean;
    models: string[];
    modelFound: boolean | null;
    capabilities: WireCapabilities;
    message: string | null;
}

/** The body of `PUT /api/ai/profiles/{id}`. */
export interface ProfileInput {
    name: string;
    kind: ProviderKind;
    url?: string;
    model: string;
    access?: Tier;
    /** `"local"` marks the user's own server under a public name as local. */
    network?: "local";
    /** Left out for the default (`MAX_TOOL_ROUNDS_DEFAULT`): a PUT replaces the profile, so absent means default. */
    maxToolRounds?: number;
}

/** Tool rounds per answer when a profile doesn't say (TOML `max_tool_rounds`). */
export const MAX_TOOL_ROUNDS_DEFAULT = 10;
/** The most tool rounds a profile may allow. */
export const MAX_TOOL_ROUNDS_LIMIT = 50;

/**
 * The body of `POST /api/ai/discover`: what a server serves, asked while a
 * profile is still being edited. `profile` names a saved profile whose stored
 * key is used when no `key` is typed. Answered with a `WireDiscovery`.
 */
export interface DiscoverInput {
    kind: ProviderKind;
    /** Left out for a kind at its own fixed address. */
    url?: string;
    /** "local" when the user marked the server as theirs, as a save sends it. */
    network?: "local";
    key?: string;
    profile?: string;
}

/** `POST /api/ai/sessions`. */
export interface WireSession {
    id: string;
    profile: WireProfile;
    capabilities: WireCapabilities;
    promptVersion: number;
}

export type TurnEndReason = "done" | "cancelled" | "error" | "stepLimit";

/** One session event. Unknown types (a later WP's) decode as `unknown` and are skipped. */
export type AiEvent =
    | {seq: number; type: "turnStart"; turn: number; text: string}
    | {seq: number; type: "text"; text: string}
    | {seq: number; type: "reasoning"; text: string}
    | {seq: number; type: "toolCall"; id: string; name: string; arguments: unknown}
    | {seq: number; type: "toolResult"; id: string; name: string; ok: boolean; summary: string; sent: string}
    | {seq: number; type: "notice"; text: string}
    | {seq: number; type: "dataset"; id: string; title: string; rows: number}
    | {seq: number; type: "view"; dataset: string; title: string; spec: ViewSpec}
    | {seq: number; type: "unverified"; numbers: string[]}
    | {seq: number; type: "proposal"; id: string; title: string; approvable: boolean; files: number; failed: string[]}
    | {seq: number; type: "proposalState"; id: string; state: ProposalState}
    | {seq: number; type: "error"; message: string}
    | {seq: number; type: "turnEnd"; reason: TurnEndReason}
    | {seq: number; type: "unknown"; name: string};

/** `GET /api/ai/sessions/{id}/events`. */
export interface WireEvents {
    events: AiEvent[];
    next: number;
    busy: boolean;
}

// ---------------------------------------------------------------------------
// Results (plan 49 WP5, §6): datasets and the views of them.
// ---------------------------------------------------------------------------

export const CHART_KINDS = ["bar", "stacked_bar", "line", "area", "pie", "waterfall"] as const;
export type ChartKind = (typeof CHART_KINDS)[number];

/** How the model asked to show a dataset. It names columns; it never supplies values or colours. */
export type ViewSpec = {kind: "table"} | {kind: ChartKind; x: string; y: string[]};

export const COLUMN_KINDS = ["text", "date", "account", "amount", "int"] as const;
export type ColumnKind = (typeof COLUMN_KINDS)[number];

export interface DatasetColumn {
    name: string;
    kind: ColumnKind;
}

/** One commodity's exact quantity in an amount cell. */
export interface CellAmount {
    commodity: string;
    qty: Dec;
}

/** An amount: the journal's own formatting, and the exact quantities behind it (possibly several commodities). */
export interface AmountCell {
    display: string;
    amounts: CellAmount[];
}

/** A dataset cell: empty, text/date/account, a whole number, or an amount. */
export type DatasetCell = null | string | number | AmountCell;

/** `GET /api/ai/sessions/{id}/datasets/{dataset}`: one page of rows. */
export interface WireDataset {
    id: string;
    title: string;
    columns: DatasetColumn[];
    /** Rows in the whole dataset. */
    total: number;
    /** Where this page starts. */
    offset: number;
    rows: DatasetCell[][];
    /** The steps that made it: the tool call, then each transform. */
    provenance: string[];
    /** The hledger command to rerun it, when there is one. */
    command: string | null;
    /** The engine cut the dataset short when it was made. */
    truncated: boolean;
}

// ---------------------------------------------------------------------------
// Attachments (plan 49 WP9, §8)
// ---------------------------------------------------------------------------

export const ATTACHMENT_KINDS = ["pdf", "email", "image", "text"] as const;
export type AttachmentKind = (typeof ATTACHMENT_KINDS)[number];

/** `POST …/attachments`: exactly what the model will read. */
export interface WireAttachment {
    id: string;
    name: string;
    kind: AttachmentKind;
    /** The extracted text the model reads ("" for an image). */
    text: string;
    /** Notes for the user (e.g. "used the HTML part"). */
    notes: string[];
    /** It is an image, sent as one (only to a model that reads images). */
    image: boolean;
}

// ---------------------------------------------------------------------------
// Proposals and changesets (plan 49 WP6–7, §7)
// ---------------------------------------------------------------------------

/** Where a proposal stands. Only `pending` can ever be approved (A10). */
export type ProposalState =
    {state: "pending"} | {state: "applied"; changeset: string} | {state: "discarded"} | {state: "superseded"; by: string} | {state: "sentBack"};

/** One check on a staged proposal. `ok: null` = not run (doesn't block); `declared` = an invariant the assistant promised. */
export interface ProposalCheck {
    name: string;
    ok: boolean | null;
    detail: string;
    declared: boolean;
    /** Advice rather than a check (ok is null): never blocks approval. */
    note: boolean;
}

/** One file a proposal changes, as a unified diff. */
export interface ProposalFile {
    id: string;
    diff: string;
}

/**
 * One `include` line a proposal adds or removes (issue #157). A changed include
 * is one removed plus one added. `line` is the directive as written.
 */
export interface IncludeChange {
    file: string;
    change: "added" | "removed";
    line: string;
}

/** `GET /api/ai/sessions/{sid}/proposals/{pid}`. */
export interface WireProposal {
    id: string;
    title: string;
    rationale: string;
    /** One summary line per edit. */
    edits: string[];
    /** The edits staged (indices into `edits`). */
    selection: number[];
    state: ProposalState;
    /** No check failed, something changes, and it is pending. */
    approvable: boolean;
    files: ProposalFile[];
    checks: ProposalCheck[];
    /**
     * Every `include` the proposal adds or removes: which files the books are
     * read from. Empty almost always; the card gates approval on it.
     */
    includeChanges: IncludeChange[];
    /**
     * What a host's own file proposal writes (plan 57 phase 8, Reporter): a
     * report block, a whole report, or tracker entries. Absent on an ordinary
     * change to the books (Ledgeline's every proposal).
     */
    kind?: ProposalKind;
    /** The report a `block` or `report` proposal writes, relative to the folder. */
    report?: string | null;
}

/** A host file proposal's kind (absent: an ordinary change to the books). */
export type ProposalKind = "block" | "report" | "entries";

export const PROPOSAL_KINDS: readonly ProposalKind[] = ["block", "report", "entries"];

/** `POST …/approve`. */
export type ApproveOutcome =
    | {applied: true; changeset: string; proposal: WireProposal}
    /** The books changed since staging: checked again, to review again. */
    | {applied: false; restaged: true; message: string; proposal: WireProposal};

/** One applied changeset in the books' history (kept across restarts, A3). */
export interface WireChangeset {
    id: string;
    title: string;
    /** RFC 3339. */
    appliedAt: string;
    files: string[];
    undone: boolean;
}

/** `GET /api/ai/changesets`. */
export interface WireChangesets {
    changesets: WireChangeset[];
    keep: number;
}

/** `POST /api/ai/changesets/{id}/undo`. */
export interface WireUndo {
    id: string;
    title: string;
    undone: boolean;
}

/** A saved report (plan 49 §6.3): the recipe that makes a result, never its numbers. */
export interface WireRecipe {
    /** `null` only for an entry the engine couldn't read (a hand edit). */
    id: string | null;
    name: string;
    title: string;
    /** The books it was made on. */
    ledger: string;
    /** Made on the books that are open. */
    thisLedger: boolean;
    created: string;
    /** `null` when the entry couldn't be read, or its view isn't one this build draws. */
    view: ViewSpec | null;
    /** How it is made, one step per line: the tool call, then each transform. */
    steps: string[];
    /** Why it can't be run (a hand edit the engine refuses), if it can't. */
    problem: string | null;
}

/** `GET /api/ai/recipes`, and the answer to a rename or delete. */
export interface WireRecipes {
    recipes: WireRecipe[];
    max: number;
}

/** `POST /api/ai/recipes/{id}/run`: the run's datasets live in `session`, fetched like a chat's. */
export interface WireRecipeRun {
    id: string;
    name: string;
    session: string;
    datasets: string[];
    view: {dataset: string; title: string; spec: ViewSpec};
}
