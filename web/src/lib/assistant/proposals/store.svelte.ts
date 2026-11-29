// Proposals and changesets (plan 49 §7): the details behind each proposal
// card, the actions on it, and the books' undo history.
//
// This is the only part of the SPA that writes the user's books on the
// assistant's behalf, so it does as little as it can on its own:
//
// - It never decides whether a proposal may be approved. The engine says
//   (`approvable`, A10) and the card only offers Approve when the engine's
//   latest answer says pending AND approvable.
// - Approve sends `{}` when the user kept the staged selection, and the exact
//   indices otherwise; the engine stages and checks a different subset again
//   before writing anything.
// - "The books changed since this was checked" (restaged) is shown as a
//   notice beside the refreshed card: the user reviews and approves again.
// - Refusals (409) are the engine's own sentences; an undo refusal, which
//   names the files changed since, is shown exactly as sent.
// - After a write the journal is re-read the way every other write in the
//   SPA does it (`journal.refresh({force: true})`, injected here as
//   `onBooksChanged`).

import {NotFoundError} from "#lib/api/native.js";
import type {AssistantApi} from "../api";
import {sentence} from "../transcript";
import type {WireChangesets, WireProposal} from "../types";

export type ProposalDetails = {status: "loading"} | {status: "ready"; data: WireProposal} | {status: "gone" | "error"; message: string};

export type ProposalAction = "approve" | "discard" | "sendBack";

export interface ProposalDeps {
    getApi: () => AssistantApi | null;
    /** The engine answered with a proposal's new body: bring its transcript card up to date. */
    onProposal: (sessionId: string, proposal: WireProposal) => void;
    /** A send-back started an assistant turn: follow it like a sent message. */
    onTurnStarted: (turn: number) => void;
    /** Something was written to (or restored in) the books: re-read them. */
    onBooksChanged: () => void;
}

/** Said for a proposal the engine no longer has (its conversation ended). */
export const PROPOSAL_GONE = "This proposal is no longer kept: its conversation has ended.";

const keyOf = (sessionId: string, proposalId: string): string => `${sessionId}/${proposalId}`;
const message = (error: unknown): string => sentence(error instanceof Error ? error.message : String(error));

export class AssistantProposals {
    /** Each proposal's details, by `session/proposal`. */
    details = $state.raw<Record<string, ProposalDetails>>({});
    /** The action in flight on a proposal. */
    busy = $state.raw<Record<string, ProposalAction>>({});
    /** The last refusal for a proposal (a 409's sentence). */
    errors = $state.raw<Record<string, string>>({});
    /** "The books changed since this was checked": shown until the next approve. */
    notices = $state.raw<Record<string, string>>({});

    /** Changesets undone from this window, by id (the history says so too once re-read). */
    undone = $state.raw<Record<string, true>>({});
    /** Changesets with an undo in flight. */
    undoing = $state.raw<Record<string, true>>({});
    /** Why an undo was refused, verbatim from the engine (it names the files changed since). */
    undoErrors = $state.raw<Record<string, string>>({});

    /** The books' changeset history, once asked for. */
    history = $state.raw<WireChangesets | null>(null);
    historyLoading = $state(false);
    historyError = $state<string | null>(null);

    readonly #deps: ProposalDeps;
    #revisions: Record<string, number> = {};
    #epoch = 0;
    /** Re-reads forced after a refusal: each gets its own (negative) revision. */
    #reloads = 0;

    constructor(deps: ProposalDeps) {
        this.#deps = deps;
    }

    #set<T>(map: Record<string, T>, key: string, value: T | undefined): Record<string, T> {
        const next = {...map};
        if (value === undefined) delete next[key];
        else next[key] = value;
        return next;
    }

    detailsOf(sessionId: string, proposalId: string): ProposalDetails | null {
        return this.details[keyOf(sessionId, proposalId)] ?? null;
    }
    busyOf(sessionId: string, proposalId: string): ProposalAction | null {
        return this.busy[keyOf(sessionId, proposalId)] ?? null;
    }
    errorOf(sessionId: string, proposalId: string): string | null {
        return this.errors[keyOf(sessionId, proposalId)] ?? null;
    }
    noticeOf(sessionId: string, proposalId: string): string | null {
        return this.notices[keyOf(sessionId, proposalId)] ?? null;
    }
    isUndone(changesetId: string): boolean {
        return this.undone[changesetId] === true || this.history?.changesets.some((c) => c.id === changesetId && c.undone) === true;
    }

    /** Read a proposal's details for the card's `revision` (a re-stage moves it), unless already read for it. */
    async load(sessionId: string, proposalId: string, revision: number): Promise<void> {
        const key = keyOf(sessionId, proposalId);
        if (this.#revisions[key] === revision && this.details[key] !== undefined && this.details[key].status !== "error") return;
        const api = this.#deps.getApi();
        if (api === null) return;
        this.#revisions[key] = revision;
        const epoch = this.#epoch;
        if (this.details[key]?.status !== "ready") this.details = this.#set(this.details, key, {status: "loading"});
        try {
            const data = await api.proposal(sessionId, proposalId);
            if (epoch !== this.#epoch || this.#revisions[key] !== revision) return;
            this.details = this.#set(this.details, key, {status: "ready", data});
        } catch (error) {
            if (epoch !== this.#epoch || this.#revisions[key] !== revision) return;
            this.details = this.#set(
                this.details,
                key,
                error instanceof NotFoundError ? {status: "gone", message: PROPOSAL_GONE} : {status: "error", message: message(error)}
            );
        }
    }

    #adopt(sessionId: string, proposal: WireProposal): void {
        this.details = this.#set(this.details, keyOf(sessionId, proposal.id), {status: "ready", data: proposal});
        this.#deps.onProposal(sessionId, proposal);
    }

    async #act(sessionId: string, proposalId: string, action: ProposalAction, run: (api: AssistantApi) => Promise<void>): Promise<boolean> {
        const key = keyOf(sessionId, proposalId);
        const api = this.#deps.getApi();
        if (api === null || this.busy[key] !== undefined) return false;
        this.busy = this.#set(this.busy, key, action);
        this.errors = this.#set(this.errors, key, undefined);
        try {
            await run(api);
            return true;
        } catch (error) {
            this.errors = this.#set(this.errors, key, message(error));
            // A refusal may mean the proposal moved on (applied elsewhere, superseded): show where it is now.
            this.#reloads += 1;
            await this.load(sessionId, proposalId, -this.#reloads).catch(() => {});
            return false;
        } finally {
            this.busy = this.#set(this.busy, key, undefined);
        }
    }

    /**
     * Approve: `edits` undefined writes the staged edits; a list writes exactly
     * those, after the engine checks them again. Resolves true when written.
     */
    async approve(sessionId: string, proposalId: string, edits?: readonly number[]): Promise<boolean> {
        let written = false;
        await this.#act(sessionId, proposalId, "approve", async (api) => {
            const outcome = await api.approve(sessionId, proposalId, edits);
            this.#adopt(sessionId, outcome.proposal);
            if (outcome.applied) {
                this.notices = this.#set(this.notices, keyOf(sessionId, proposalId), undefined);
                written = true;
                this.#deps.onBooksChanged();
                if (this.history !== null) void this.loadHistory();
            } else {
                this.notices = this.#set(this.notices, keyOf(sessionId, proposalId), outcome.message);
            }
        });
        return written;
    }

    discard(sessionId: string, proposalId: string): Promise<boolean> {
        return this.#act(sessionId, proposalId, "discard", async (api) => this.#adopt(sessionId, await api.discard(sessionId, proposalId)));
    }

    /** Send back for revision, with the user's comment if any: the assistant starts a new turn. */
    sendBack(sessionId: string, proposalId: string, comment: string): Promise<boolean> {
        return this.#act(sessionId, proposalId, "sendBack", async (api) => {
            const trimmed = comment.trim();
            const turn = await api.sendBack(sessionId, proposalId, trimmed === "" ? undefined : trimmed);
            this.#deps.onTurnStarted(turn);
        });
    }

    /** Undo a changeset. Resolves true when the files were restored; a refusal is kept verbatim in `undoErrors`. */
    async undo(changesetId: string): Promise<boolean> {
        const api = this.#deps.getApi();
        if (api === null || this.undoing[changesetId] === true) return false;
        this.undoing = this.#set(this.undoing, changesetId, true);
        this.undoErrors = this.#set(this.undoErrors, changesetId, undefined);
        try {
            await api.undo(changesetId);
            this.undone = this.#set(this.undone, changesetId, true);
            this.#deps.onBooksChanged();
            if (this.history !== null) void this.loadHistory();
            return true;
        } catch (error) {
            this.undoErrors = this.#set(this.undoErrors, changesetId, error instanceof Error ? error.message : String(error));
            return false;
        } finally {
            this.undoing = this.#set(this.undoing, changesetId, undefined);
        }
    }

    /** Read the books' changeset history from the engine (it survives restarts; chat memory doesn't). */
    async loadHistory(): Promise<void> {
        const api = this.#deps.getApi();
        if (api === null) return;
        this.historyLoading = true;
        try {
            this.history = await api.changesets();
            this.historyError = null;
        } catch (error) {
            this.historyError = message(error);
        } finally {
            this.historyLoading = false;
        }
    }

    /** New chat: forget the cards' details. The books' history and what was undone stay. */
    clear(): void {
        this.#epoch += 1;
        this.#revisions = {};
        this.details = {};
        this.busy = {};
        this.errors = {};
        this.notices = {};
    }
}
