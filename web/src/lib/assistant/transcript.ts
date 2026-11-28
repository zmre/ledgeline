// The chat transcript as the screen shows it, built from session events
// (plan 49). Pure: `applyEvents(items, events)` → new items, so the store
// stays a thin loop around it and every rule here is unit-tested.
//
// - `text` and `reasoning` arrive a few words at a time (merged per poll):
//   each appends to the message it continues, or starts a new one after
//   anything else.
// - `turnStart` is the engine's echo of a user message. The store shows the
//   message as soon as it is sent, so an echo for a turn already shown is
//   dropped.
// - A turn that ends `done` adds nothing; any other ending says so.

import type {AiEvent, ProposalState, TurnEndReason, ViewSpec, WireProposal} from "./types";

export type ChatItem =
    /** `attachments`: the files sent with it, by name (their text is never shown here). */
    | {key: string; kind: "user"; text: string; turn: number | null; attachments?: AttachedFile[]}
    /** `unverified`: numbers in it no tool result contained (§6.4), set when the turn's answer is final. */
    | {key: string; kind: "assistant"; text: string; unverified?: string[]}
    | {key: string; kind: "reasoning"; text: string}
    | {key: string; kind: "toolCall"; id: string; name: string; arguments: string}
    | {key: string; kind: "toolResult"; id: string; name: string; ok: boolean; summary: string; sent: string}
    | {key: string; kind: "notice"; text: string}
    /**
     * A staged proposal's card (WP6). One per proposal: a re-staged proposal
     * (same id) updates this card, and `revision` moves so the card re-reads
     * its details.
     */
    | {
          key: string;
          kind: "proposal";
          sessionId: string;
          proposalId: string;
          title: string;
          approvable: boolean;
          files: number;
          failed: string[];
          state: ProposalState;
          revision: number;
      }
    /** A tool result kept as a dataset (WP5): a line with Show. */
    | {key: string; kind: "dataset"; sessionId: string; datasetId: string; title: string; rows: number}
    /** The model put a dataset in the results pane; `key` is also the results tab's key. */
    | {key: string; kind: "view"; sessionId: string; datasetId: string; title: string; spec: ViewSpec}
    | {key: string; kind: "error"; message: string}
    | {key: string; kind: "ended"; reason: Exclude<TurnEndReason, "done">};

/** What a turn that did not finish normally says. */
export const TURN_END_TEXT: Record<Exclude<TurnEndReason, "done">, string> = {
    cancelled: "Stopped.",
    error: "The answer stopped because of an error.",
    stepLimit: "Stopped after too many steps. Ask again more narrowly, or split the question.",
};

/** Tool arguments as readable JSON; anything unprintable still shows something. */
export function formatArguments(args: unknown): string {
    if (typeof args === "string") return args;
    try {
        return JSON.stringify(args, null, 2) ?? String(args);
    } catch {
        return String(args);
    }
}

function appendTo(items: ChatItem[], kind: "assistant" | "reasoning", text: string, key: string): void {
    const last = items[items.length - 1];
    if (last !== undefined && last.kind === kind) items[items.length - 1] = {...last, text: last.text + text};
    else items.push({key, kind, text});
}

/** `items` with `events` applied. Never mutates its input. */
export function applyEvents(items: readonly ChatItem[], events: readonly AiEvent[], sessionKey = "s"): ChatItem[] {
    const next = [...items];
    for (const event of events) {
        const key = `${sessionKey}-${event.seq}`;
        switch (event.type) {
            case "turnStart": {
                const shown = next.some((item) => item.kind === "user" && item.turn === event.turn);
                if (!shown) {
                    // The engine's echo carries each attachment's extracted text, wrapped as untrusted data:
                    // show the user's words and chips, never the attachment's contents as their message.
                    const {text, attachments} = splitAttachments(event.text);
                    next.push({key, kind: "user", text, turn: event.turn, ...(attachments.length > 0 ? {attachments} : {})});
                }
                break;
            }
            case "text":
                if (event.text !== "") appendTo(next, "assistant", event.text, key);
                break;
            case "reasoning":
                if (event.text !== "") appendTo(next, "reasoning", event.text, key);
                break;
            case "toolCall":
                next.push({key, kind: "toolCall", id: event.id, name: event.name, arguments: formatArguments(event.arguments)});
                break;
            case "toolResult":
                next.push({key, kind: "toolResult", id: event.id, name: event.name, ok: event.ok, summary: event.summary, sent: event.sent});
                break;
            case "notice":
                next.push({key, kind: "notice", text: event.text});
                break;
            case "dataset":
                next.push({key, kind: "dataset", sessionId: sessionKey, datasetId: event.id, title: event.title, rows: event.rows});
                break;
            case "view":
                next.push({key, kind: "view", sessionId: sessionKey, datasetId: event.dataset, title: event.title, spec: event.spec});
                break;
            case "proposal": {
                const at = findProposal(next, sessionKey, event.id);
                const card = {title: event.title, approvable: event.approvable, files: event.files, failed: event.failed, state: {state: "pending"} as const};
                if (at === -1) next.push({key, kind: "proposal", sessionId: sessionKey, proposalId: event.id, ...card, revision: event.seq});
                else next[at] = {...(next[at] as ProposalItem), ...card, revision: event.seq};
                break;
            }
            case "proposalState": {
                const at = findProposal(next, sessionKey, event.id);
                if (at !== -1) {
                    const card = next[at] as ProposalItem;
                    // Only a pending proposal can be approved: anything else is never approvable here either.
                    next[at] = {...card, state: event.state, approvable: event.state.state === "pending" && card.approvable};
                }
                break;
            }
            case "unverified": {
                // The turn's final answer is its last assistant message: mark the numbers there,
                // and never in an earlier turn's answer.
                let at = next.length - 1;
                while (at >= 0 && next[at].kind !== "assistant" && next[at].kind !== "user") at -= 1;
                const target = next[at];
                if (target !== undefined && target.kind === "assistant" && event.numbers.length > 0) {
                    next[at] = {...target, unverified: [...new Set([...(target.unverified ?? []), ...event.numbers])]};
                }
                break;
            }
            case "error":
                next.push({key, kind: "error", message: event.message});
                break;
            case "turnEnd":
                if (event.reason !== "done") next.push({key, kind: "ended", reason: event.reason});
                break;
            case "unknown":
                break;
        }
    }
    return next;
}

/** A sentence from the engine's plain-text error ("no assistant profile is set up") for the chat. */
export function sentence(message: string): string {
    const trimmed = message.trim();
    if (trimmed === "") return trimmed;
    const capital = trimmed[0].toUpperCase() + trimmed.slice(1);
    return /[.?!:]$/.test(capital) ? capital : `${capital}.`;
}

export type ProposalItem = Extract<ChatItem, {kind: "proposal"}>;

function findProposal(items: readonly ChatItem[], sessionId: string, proposalId: string): number {
    return items.findIndex((item) => item.kind === "proposal" && item.sessionId === sessionId && item.proposalId === proposalId);
}

/** `items` with a proposal's card brought up to date from the engine's answer (approve, discard). Never adds a card. */
export function withProposal(items: readonly ChatItem[], sessionId: string, proposal: WireProposal): ChatItem[] {
    const at = findProposal(items, sessionId, proposal.id);
    if (at === -1) return [...items];
    const next = [...items];
    const card = next[at] as ProposalItem;
    next[at] = {
        ...card,
        title: proposal.title,
        approvable: proposal.approvable && proposal.state.state === "pending",
        files: proposal.files.length,
        failed: proposal.checks.filter((check) => check.ok === false).map((check) => check.name),
        state: proposal.state,
    };
    return next;
}

/** The DOM id of a proposal's card, for "replaced by p2" to scroll to. */
export const proposalAnchor = (sessionId: string, proposalId: string): string => `proposal-${sessionId}-${proposalId}`.replace(/[^A-Za-z0-9_-]/g, "_");

/** A file sent with a message, as its chip shows it. */
export interface AttachedFile {
    name: string;
    image: boolean;
}

const BLOCK_OPEN = '<untrusted source="attachment" name="';
const IMAGE_OPEN = "[Attached image: ";
const BLOCK_CLOSE = "\n</untrusted>";

/** Where the next attachment block starts, at `from` (just after a "\n\n" separator) or nowhere. */
const startsBlock = (text: string, at: number): boolean => text.startsWith(BLOCK_OPEN, at) || text.startsWith(IMAGE_OPEN, at);

/**
 * A user message as the engine echoes it, split into the user's own words and
 * the files attached (plan 49 §8). The engine appends, after the words and a
 * blank line each, `<untrusted source="attachment" name="X">\n…\n</untrusted>`
 * for a document (a `"` in the name becomes `'`) and `[Attached image: X]`
 * for an image.
 *
 * The attachment's text is attacker-controlled and may itself contain a fake
 * `</untrusted>`, so a block only ends at a close that is followed by the end
 * of the message or by the next block's opening. Nothing after the first
 * block is ever shown as the user's words.
 */
export function splitAttachments(message: string): {text: string; attachments: AttachedFile[]} {
    let start = -1;
    for (let at = message.indexOf("\n\n"); at !== -1; at = message.indexOf("\n\n", at + 1)) {
        if (startsBlock(message, at + 2)) {
            start = at;
            break;
        }
    }
    if (start === -1) return {text: message, attachments: []};
    const attachments: AttachedFile[] = [];
    let at = start + 2;
    while (at < message.length) {
        if (message.startsWith(IMAGE_OPEN, at)) {
            const end = message.indexOf("\n", at);
            const line = end === -1 ? message.slice(at) : message.slice(at, end);
            attachments.push({name: line.slice(IMAGE_OPEN.length).replace(/\]$/, ""), image: true});
            if (end === -1) break;
            at = end + 2; // past the blank line
            continue;
        }
        if (message.startsWith(BLOCK_OPEN, at)) {
            const nameEnd = message.indexOf('">\n', at + BLOCK_OPEN.length);
            attachments.push({name: nameEnd === -1 ? "attachment" : message.slice(at + BLOCK_OPEN.length, nameEnd), image: false});
            // The block's real end: a close followed by the end, or by the next block.
            let close = message.indexOf(BLOCK_CLOSE, nameEnd === -1 ? at : nameEnd);
            while (close !== -1) {
                const after = close + BLOCK_CLOSE.length;
                if (after === message.length || (message.startsWith("\n\n", after) && startsBlock(message, after + 2))) break;
                close = message.indexOf(BLOCK_CLOSE, close + 1);
            }
            if (close === -1) break;
            at = close + BLOCK_CLOSE.length + 2;
            continue;
        }
        break;
    }
    return {text: message.slice(0, start), attachments};
}
