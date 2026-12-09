// Decoders for the assistant routes (plan 49): raw JSON in, the typed wire
// shapes of `./types` out, or an `ApiShapeError` naming the field that broke.
//
// Strict like `#lib/sync/decode`: the engine answers every field, so an absent
// or mistyped one is a broken contract rather than a default. The one
// leniency is an event of a type this build doesn't know (a later work
// package's), which decodes as `unknown` so an older SPA skips it.

import {ApiShapeError} from "#ui/api/client.js";
import {arr, bool, decodeViewDec, num, obj, str, strings} from "#ui/api/decode.js";
import {
    ATTACHMENT_KINDS,
    CHART_KINDS,
    COLUMN_KINDS,
    MAX_TOOL_ROUNDS_DEFAULT,
    NETWORKS,
    PROVIDER_KINDS,
    TIERS,
    type AiEvent,
    type ApproveOutcome,
    type WireAttachment,
    type DatasetCell,
    type IncludeChange,
    PROPOSAL_KINDS,
    type ProposalKind,
    type ProposalState,
    type WireChangeset,
    type WireChangesets,
    type WireProposal,
    type WireRecipe,
    type WireRecipeRun,
    type WireRecipes,
    type WireUndo,
    type DatasetColumn,
    type ViewSpec,
    type WireDataset,
    type TurnEndReason,
    type WireAiConfig,
    type WireAiStatus,
    type WireCapabilities,
    type WireDiscovery,
    type WireEvents,
    type WireProfile,
    type WireSession,
} from "./types";

const TURN_END_REASONS: readonly TurnEndReason[] = ["done", "cancelled", "error", "stepLimit"];

function oneOf<T extends string>(list: readonly T[], value: unknown, ctx: string): T {
    if (typeof value !== "string" || !(list as readonly string[]).includes(value)) throw new ApiShapeError(`${ctx}: unexpected value ${JSON.stringify(value)}`);
    return value as T;
}
const optStr = (value: unknown, ctx: string): string | null => (value === null ? null : str(value, ctx));
const optBool = (value: unknown, ctx: string): boolean | null => (value === null ? null : bool(value, ctx));
const optNum = (value: unknown, ctx: string): number | null => (value === null ? null : num(value, ctx));

export function decodeCapabilities(raw: unknown, ctx = "ai capabilities"): WireCapabilities {
    const c = obj(raw, ctx);
    return {tools: bool(c.tools, `${ctx} tools`), vision: bool(c.vision, `${ctx} vision`), contextWindow: optNum(c.contextWindow, `${ctx} contextWindow`)};
}

export function decodeProfile(raw: unknown, ctx = "ai profile"): WireProfile {
    const p = obj(raw, ctx);
    return {
        id: str(p.id, `${ctx} id`),
        name: str(p.name, `${ctx} name`),
        kind: oneOf(PROVIDER_KINDS, p.kind, `${ctx} kind`),
        url: str(p.url, `${ctx} url`),
        model: str(p.model, `${ctx} model`),
        access: oneOf(TIERS, p.access, `${ctx} access`),
        network: oneOf(NETWORKS, p.network, `${ctx} network`),
        markedLocal: bool(p.markedLocal, `${ctx} markedLocal`),
        hasKey: bool(p.hasKey, `${ctx} hasKey`),
        needsKey: bool(p.needsKey, `${ctx} needsKey`),
        // The one optional profile field: an engine from before it existed
        // never sends it, and its rounds were the default.
        maxToolRounds: p.maxToolRounds === undefined ? MAX_TOOL_ROUNDS_DEFAULT : num(p.maxToolRounds, `${ctx} maxToolRounds`),
        capabilities: p.capabilities === null ? null : decodeCapabilities(p.capabilities, `${ctx} capabilities`),
    };
}

export function decodeAiStatus(raw: unknown): WireAiStatus {
    const s = obj(raw, "ai status");
    return {
        built: bool(s.built, "ai status built"),
        enabled: bool(s.enabled, "ai status enabled"),
        configured: bool(s.configured, "ai status configured"),
        disabledForLedger: bool(s.disabledForLedger, "ai status disabledForLedger"),
        profile: s.profile === null ? null : decodeProfile(s.profile, "ai status profile"),
        // An engine from before per-chat profiles sends no list.
        profiles: s.profiles === undefined ? [] : arr(s.profiles, "ai status profiles").map((p, i) => decodeProfile(p, `ai status profiles[${i}]`)),
    };
}

export function decodeAiConfig(raw: unknown): WireAiConfig {
    const c = obj(raw, "ai config");
    return {
        profiles: arr(c.profiles, "ai config profiles").map((p, i) => decodeProfile(p, `ai config profiles[${i}]`)),
        default: optStr(c.default, "ai config default"),
        active: optStr(c.active, "ai config active"),
        ledgerProfile: optStr(c.ledgerProfile, "ai config ledgerProfile"),
        disabledForLedger: bool(c.disabledForLedger, "ai config disabledForLedger"),
        issues: [...strings(c.issues, "ai config issues")],
        keychain: bool(c.keychain, "ai config keychain"),
    };
}

export function decodeDiscovery(raw: unknown): WireDiscovery {
    const d = obj(raw, "ai check");
    return {
        reachable: bool(d.reachable, "ai check reachable"),
        checked: bool(d.checked, "ai check checked"),
        models: [...strings(d.models, "ai check models")],
        modelFound: optBool(d.modelFound, "ai check modelFound"),
        capabilities: decodeCapabilities(d.capabilities, "ai check capabilities"),
        message: optStr(d.message, "ai check message"),
    };
}

export function decodeSession(raw: unknown): WireSession {
    const s = obj(raw, "ai session");
    return {
        id: str(s.id, "ai session id"),
        profile: decodeProfile(s.profile, "ai session profile"),
        capabilities: decodeCapabilities(s.capabilities, "ai session capabilities"),
        promptVersion: num(s.promptVersion, "ai session promptVersion"),
    };
}

export function decodeEvent(raw: unknown, ctx = "ai event"): AiEvent {
    const e = obj(raw, ctx);
    const seq = num(e.seq, `${ctx} seq`);
    const type = str(e.type, `${ctx} type`);
    switch (type) {
        case "turnStart":
            return {seq, type, turn: num(e.turn, `${ctx} turn`), text: str(e.text, `${ctx} text`)};
        case "text":
        case "reasoning":
        case "notice":
            return {seq, type, text: str(e.text, `${ctx} text`)};
        case "toolCall":
            if (!("arguments" in e)) throw new ApiShapeError(`${ctx} arguments: missing`);
            return {seq, type, id: str(e.id, `${ctx} id`), name: str(e.name, `${ctx} name`), arguments: e.arguments};
        case "toolResult":
            return {
                seq,
                type,
                id: str(e.id, `${ctx} id`),
                name: str(e.name, `${ctx} name`),
                ok: bool(e.ok, `${ctx} ok`),
                summary: str(e.summary, `${ctx} summary`),
                sent: str(e.sent, `${ctx} sent`),
            };
        case "dataset":
            return {seq, type, id: str(e.id, `${ctx} id`), title: str(e.title, `${ctx} title`), rows: num(e.rows, `${ctx} rows`)};
        case "view":
            return {seq, type, dataset: str(e.dataset, `${ctx} dataset`), title: str(e.title, `${ctx} title`), spec: decodeViewSpec(e.spec, `${ctx} spec`)};
        case "unverified":
            return {seq, type, numbers: [...strings(e.numbers, `${ctx} numbers`)]};
        case "proposal":
            return {
                seq,
                type,
                id: str(e.id, `${ctx} id`),
                title: str(e.title, `${ctx} title`),
                approvable: bool(e.approvable, `${ctx} approvable`),
                files: num(e.files, `${ctx} files`),
                failed: [...strings(e.failed, `${ctx} failed`)],
            };
        case "proposalState":
            return {seq, type, id: str(e.id, `${ctx} id`), state: decodeProposalState(e.state, `${ctx} state`)};
        case "trimmed":
            // Shown as a notice: the user must know the model can't see the start of the chat.
            return {seq, type: "notice", text: trimmedNotice(num(e.dropped, `${ctx} dropped`))};
        case "emptyReply":
            // A retry is worth a line; the last empty reply comes with its own error.
            return bool(e.retried, `${ctx} retried`) ? {seq, type: "notice", text: EMPTY_REPLY_NOTICE} : {seq, type: "unknown", name: type};
        case "stalled":
            return {seq, type: "notice", text: STALLED_NOTICE};
        case "error":
            return {seq, type, message: str(e.message, `${ctx} message`)};
        case "turnEnd":
            return {seq, type, reason: oneOf(TURN_END_REASONS, e.reason, `${ctx} reason`)};
        default:
            return {seq, type: "unknown", name: type};
    }
}

export function decodeEvents(raw: unknown): WireEvents {
    const r = obj(raw, "ai events");
    return {
        events: arr(r.events, "ai events events").map((e, i) => decodeEvent(e, `ai events[${i}]`)),
        next: num(r.next, "ai events next"),
        busy: bool(r.busy, "ai events busy"),
    };
}

/** `{turn}`, the answer to sending a message. */
export function decodeTurn(raw: unknown): number {
    return num(obj(raw, "ai message").turn, "ai message turn");
}

/** `{cancelled}` */
export function decodeCancelled(raw: unknown): boolean {
    return bool(obj(raw, "ai cancel").cancelled, "ai cancel cancelled");
}

export function decodeViewSpec(raw: unknown, ctx = "ai view spec"): ViewSpec {
    const s = obj(raw, ctx);
    if (s.kind === "table") return {kind: "table"};
    const kind = oneOf(CHART_KINDS, s.kind, `${ctx} kind`);
    const y = [...strings(s.y, `${ctx} y`)];
    if (y.length === 0) throw new ApiShapeError(`${ctx} y: expected at least one column`);
    return {kind, x: str(s.x, `${ctx} x`), y};
}

function decodeColumn(raw: unknown, ctx: string): DatasetColumn {
    const c = obj(raw, ctx);
    return {name: str(c.name, `${ctx} name`), kind: oneOf(COLUMN_KINDS, c.kind, `${ctx} kind`)};
}

/** A cell, checked against its column's kind: a number in a text column is a broken contract, not a value. */
export function decodeCell(raw: unknown, column: DatasetColumn, ctx: string): DatasetCell {
    if (raw === null) return null;
    switch (column.kind) {
        case "text":
        case "date":
        case "account":
            return str(raw, ctx);
        case "int": {
            const n = num(raw, ctx);
            if (!Number.isInteger(n)) throw new ApiShapeError(`${ctx}: expected a whole number`);
            return n;
        }
        case "amount": {
            const a = obj(raw, ctx);
            return {
                display: str(a.display, `${ctx} display`),
                amounts: arr(a.amounts, `${ctx} amounts`).map((item, i) => {
                    const entry = obj(item, `${ctx} amounts[${i}]`);
                    return {commodity: str(entry.commodity, `${ctx} amounts[${i}] commodity`), qty: decodeViewDec(entry.qty, `${ctx} amounts[${i}] qty`)};
                }),
            };
        }
    }
}

export function decodeDataset(raw: unknown): WireDataset {
    const d = obj(raw, "ai dataset");
    const columns = arr(d.columns, "ai dataset columns").map((c, i) => decodeColumn(c, `ai dataset columns[${i}]`));
    const rows = arr(d.rows, "ai dataset rows").map((row, r) => {
        const cells = arr(row, `ai dataset rows[${r}]`);
        if (cells.length !== columns.length) throw new ApiShapeError(`ai dataset rows[${r}]: expected ${columns.length} cells, got ${cells.length}`);
        return cells.map((cell, c) => decodeCell(cell, columns[c], `ai dataset rows[${r}][${c}]`));
    });
    return {
        id: str(d.id, "ai dataset id"),
        title: str(d.title, "ai dataset title"),
        columns,
        total: num(d.total, "ai dataset total"),
        offset: num(d.offset, "ai dataset offset"),
        rows,
        provenance: [...strings(d.provenance, "ai dataset provenance")],
        command: optStr(d.command, "ai dataset command"),
        truncated: bool(d.truncated, "ai dataset truncated"),
    };
}

// ---------------------------------------------------------------------------
// Proposals and changesets (WP6–7)
// ---------------------------------------------------------------------------

export function decodeProposalState(raw: unknown, ctx = "ai proposal state"): ProposalState {
    const s = obj(raw, ctx);
    const state = oneOf(["pending", "applied", "discarded", "superseded", "sentBack"] as const, s.state, `${ctx} state`);
    switch (state) {
        case "applied":
            return {state, changeset: str(s.changeset, `${ctx} changeset`)};
        case "superseded":
            return {state, by: str(s.by, `${ctx} by`)};
        default:
            return {state};
    }
}

const INCLUDE_CHANGES: readonly IncludeChange["change"][] = ["added", "removed"];

/**
 * `includeChanges` (issue #157), leniently: absent (an older engine) or not an
 * array → none, and an entry that is not a well-formed added/removed include is
 * dropped. Throwing would hide the whole card, warning and all.
 */
function decodeIncludeChanges(raw: unknown): IncludeChange[] {
    if (!Array.isArray(raw)) return [];
    return raw.flatMap((entry): IncludeChange[] => {
        if (typeof entry !== "object" || entry === null) return [];
        const {file, change, line} = entry as Record<string, unknown>;
        if (typeof file !== "string" || typeof line !== "string") return [];
        if (!(INCLUDE_CHANGES as readonly unknown[]).includes(change)) return [];
        return [{file, change: change as IncludeChange["change"], line}];
    });
}

export function decodeProposal(raw: unknown, ctx = "ai proposal"): WireProposal {
    const p = obj(raw, ctx);
    const edits = [...strings(p.edits, `${ctx} edits`)];
    const selection = arr(p.selection, `${ctx} selection`).map((n, i) => {
        const index = num(n, `${ctx} selection[${i}]`);
        if (!Number.isInteger(index) || index < 0 || index >= edits.length) throw new ApiShapeError(`${ctx} selection[${i}]: ${index} is not an edit`);
        return index;
    });
    return {
        id: str(p.id, `${ctx} id`),
        title: str(p.title, `${ctx} title`),
        rationale: str(p.rationale, `${ctx} rationale`),
        edits,
        selection,
        state: decodeProposalState(p.state, `${ctx} state`),
        approvable: bool(p.approvable, `${ctx} approvable`),
        files: arr(p.files, `${ctx} files`).map((f, i) => {
            const file = obj(f, `${ctx} files[${i}]`);
            return {id: str(file.id, `${ctx} files[${i}] id`), diff: str(file.diff, `${ctx} files[${i}] diff`)};
        }),
        checks: arr(p.checks, `${ctx} checks`).map((c, i) => {
            const check = obj(c, `${ctx} checks[${i}]`);
            return {
                name: str(check.name, `${ctx} checks[${i}] name`),
                ok: optBool(check.ok, `${ctx} checks[${i}] ok`),
                detail: str(check.detail, `${ctx} checks[${i}] detail`),
                declared: bool(check.declared, `${ctx} checks[${i}] declared`),
                // Absent from proposals saved before notes existed.
                note: check.note === undefined ? false : bool(check.note, `${ctx} checks[${i}] note`),
            };
        }),
        includeChanges: decodeIncludeChanges(p.includeChanges),
        ...decodeProposalKind(p, ctx),
    };
}

/**
 * A host file proposal's `kind` and `report` (plan 57 phase 8). Both absent on
 * an ordinary change (Ledgeline's), and then absent from the result too, so
 * its proposals decode exactly as before. An unknown kind (a later host's) is
 * dropped rather than thrown: the card then reads as a plain change.
 */
function decodeProposalKind(p: Record<string, unknown>, ctx: string): {kind?: ProposalKind; report?: string | null} {
    const out: {kind?: ProposalKind; report?: string | null} = {};
    if ((PROPOSAL_KINDS as readonly unknown[]).includes(p.kind)) out.kind = p.kind as ProposalKind;
    if (p.report !== undefined) out.report = p.report === null ? null : str(p.report, `${ctx} report`);
    return out;
}

export function decodeApprove(raw: unknown): ApproveOutcome {
    const a = obj(raw, "ai approve");
    const proposal = decodeProposal(a.proposal, "ai approve proposal");
    if (bool(a.applied, "ai approve applied")) return {applied: true, changeset: str(a.changeset, "ai approve changeset"), proposal};
    if (a.restaged !== true) throw new ApiShapeError("ai approve: neither applied nor restaged");
    return {applied: false, restaged: true, message: str(a.message, "ai approve message"), proposal};
}

export function decodeChangesets(raw: unknown): WireChangesets {
    const c = obj(raw, "ai changesets");
    return {
        changesets: arr(c.changesets, "ai changesets changesets").map((x, i): WireChangeset => {
            const r = obj(x, `ai changesets[${i}]`);
            return {
                id: str(r.id, `ai changesets[${i}] id`),
                title: str(r.title, `ai changesets[${i}] title`),
                appliedAt: str(r.appliedAt, `ai changesets[${i}] appliedAt`),
                files: [...strings(r.files, `ai changesets[${i}] files`)],
                undone: bool(r.undone, `ai changesets[${i}] undone`),
            };
        }),
        keep: num(c.keep, "ai changesets keep"),
    };
}

export function decodeUndo(raw: unknown): WireUndo {
    const u = obj(raw, "ai undo");
    return {id: str(u.id, "ai undo id"), title: str(u.title, "ai undo title"), undone: bool(u.undone, "ai undo undone")};
}

export function decodeAttachment(raw: unknown): WireAttachment {
    const a = obj(raw, "ai attachment");
    return {
        id: str(a.id, "ai attachment id"),
        name: str(a.name, "ai attachment name"),
        kind: oneOf(ATTACHMENT_KINDS, a.kind, "ai attachment kind"),
        text: str(a.text, "ai attachment text"),
        notes: [...strings(a.notes, "ai attachment notes")],
        image: bool(a.image, "ai attachment image"),
    };
}

// ---------------------------------------------------------------------------
// Saved reports (§6.3)
// ---------------------------------------------------------------------------

export function decodeRecipe(raw: unknown, ctx = "ai recipe"): WireRecipe {
    const r = obj(raw, ctx);
    let view: ViewSpec | null = null;
    if (r.view !== null) {
        // A hand-edited entry may name a view this build can't draw: it is listed with its problem, not a broken list.
        try {
            view = decodeViewSpec(r.view, `${ctx} view`);
        } catch {
            view = null;
        }
    }
    return {
        id: optStr(r.id, `${ctx} id`),
        name: str(r.name, `${ctx} name`),
        title: str(r.title, `${ctx} title`),
        ledger: str(r.ledger, `${ctx} ledger`),
        thisLedger: bool(r.thisLedger, `${ctx} thisLedger`),
        created: str(r.created, `${ctx} created`),
        view,
        steps: [...strings(r.steps, `${ctx} steps`)],
        problem: optStr(r.problem, `${ctx} problem`),
    };
}

export function decodeRecipes(raw: unknown): WireRecipes {
    const r = obj(raw, "ai recipes");
    return {
        recipes: arr(r.recipes, "ai recipes recipes").map((x, i) => decodeRecipe(x, `ai recipes[${i}]`)),
        max: num(r.max, "ai recipes max"),
    };
}

export function decodeRecipeRun(raw: unknown): WireRecipeRun {
    const r = obj(raw, "ai recipe run");
    const v = obj(r.view, "ai recipe run view");
    return {
        id: str(r.id, "ai recipe run id"),
        name: str(r.name, "ai recipe run name"),
        session: str(r.session, "ai recipe run session"),
        datasets: [...strings(r.datasets, "ai recipe run datasets")],
        view: {
            dataset: str(v.dataset, "ai recipe run view dataset"),
            title: str(v.title, "ai recipe run view title"),
            spec: decodeViewSpec(v.spec, "ai recipe run view spec"),
        },
    };
}

/** What the chat says when the model announced a step but didn't take it. */
export const STALLED_NOTICE = "The model said what it would do next but stopped. Asking it to carry on.";

/** What the chat says when the model's reply was empty and it is asked again. */
export const EMPTY_REPLY_NOTICE = "The model's reply was empty, often a tool call its server couldn't read. Asking it to try again.";

/**
 * What the chat says when the engine left the oldest exchanges out of a
 * request because the conversation outgrew the model's context.
 */
export function trimmedNotice(dropped: number): string {
    const what = dropped === 1 ? "The first exchange" : `The first ${dropped} exchanges`;
    return `${what} of this chat no longer fit in the model's context, so it can't see them now. If it seems to have forgotten something, say it again or start a new chat.`;
}
