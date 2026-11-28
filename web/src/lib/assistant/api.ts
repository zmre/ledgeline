// The assistant routes as one typed interface (plan 49): what the stores call,
// decoded. The live implementation wraps `LedgelineApi`; tests hand in their
// own, so nothing above this line knows which it is talking to.

import {LedgelineApi} from "#lib/api/native.js";
import {
    decodeAiConfig,
    decodeAiStatus,
    decodeApprove,
    decodeAttachment,
    decodeCancelled,
    decodeChangesets,
    decodeDataset,
    decodeDiscovery,
    decodeEvents,
    decodeProposal,
    decodeRecipeRun,
    decodeRecipe,
    decodeRecipes,
    decodeSession,
    decodeTurn,
    decodeUndo,
} from "./decode";
import type {
    ApproveOutcome,
    DiscoverInput,
    ProfileInput,
    WireAiConfig,
    WireAiStatus,
    WireAttachment,
    WireChangesets,
    WireDataset,
    WireDiscovery,
    WireEvents,
    WireProposal,
    WireRecipe,
    WireRecipeRun,
    WireRecipes,
    WireSession,
    WireUndo,
    ViewSpec,
} from "./types";

export interface AssistantApi {
    status(): Promise<WireAiStatus>;
    config(): Promise<WireAiConfig>;
    putProfile(id: string, profile: ProfileInput, acknowledgeAccess?: "read" | "propose"): Promise<WireAiConfig>;
    deleteProfile(id: string): Promise<WireAiConfig>;
    putKey(id: string, key: string): Promise<WireAiConfig>;
    deleteKey(id: string): Promise<WireAiConfig>;
    check(id: string): Promise<WireDiscovery>;
    /** What a server serves, for a profile still being edited. Saves nothing. */
    discover(input: DiscoverInput): Promise<WireDiscovery>;
    setDefault(id: string | null): Promise<WireAiConfig>;
    /** Open a conversation bound to profile `profile` (an id), or to the active profile. */
    openSession(profile?: string): Promise<WireSession>;
    /** Send a message, with attachment ids from `attach`. */
    send(sessionId: string, text: string, attachments?: readonly string[]): Promise<number>;
    /** Add a file to the conversation: extracted locally by the engine, answered with what the model would read. */
    attach(sessionId: string, name: string, bytes: Blob | ArrayBuffer): Promise<WireAttachment>;
    /** Long-poll; `signal` aborts it (the panel closed, the chat was reset). */
    events(sessionId: string, after: number, signal?: AbortSignal): Promise<WireEvents>;
    cancel(sessionId: string): Promise<boolean>;
    /** One page of a dataset's rows. */
    dataset(sessionId: string, datasetId: string, offset: number, limit: number): Promise<WireDataset>;
    proposal(sessionId: string, proposalId: string): Promise<WireProposal>;
    /** `edits` undefined: the staged edits as they are. */
    approve(sessionId: string, proposalId: string, edits?: readonly number[]): Promise<ApproveOutcome>;
    discard(sessionId: string, proposalId: string): Promise<WireProposal>;
    /** Starts a new turn; resolves to its number. */
    sendBack(sessionId: string, proposalId: string, comment?: string): Promise<number>;
    changesets(): Promise<WireChangesets>;
    undo(changesetId: string): Promise<WireUndo>;
    close(sessionId: string): Promise<void>;
    /** Saved reports (§6.3), the open books' first. */
    recipes(): Promise<WireRecipes>;
    /** Keep a result view's recipe under `name`. */
    saveRecipe(sessionId: string, datasetId: string, name: string, view: ViewSpec): Promise<WireRecipe>;
    renameRecipe(id: string, name: string): Promise<WireRecipes>;
    deleteRecipe(id: string): Promise<WireRecipes>;
    /** Run a saved report on today's books, without the model. */
    runRecipe(id: string): Promise<WireRecipeRun>;
}

/** How long the engine holds a poll open (its cap is 25 s). */
export const EVENTS_WAIT_MS = 25_000;
/** The poll's own deadline: the wait plus room for the answer. */
const EVENTS_TIMEOUT_MS = EVENTS_WAIT_MS + 15_000;
/** Opening a session may ask the model server what it serves first (15 s on the engine). */
const SESSION_TIMEOUT_MS = 45_000;

export function liveAssistantApi(serverUrl: string): AssistantApi {
    const api = new LedgelineApi(serverUrl);
    const slow = new LedgelineApi(serverUrl, {timeoutMs: SESSION_TIMEOUT_MS});
    return {
        status: async () => decodeAiStatus(await api.aiStatus()),
        config: async () => decodeAiConfig(await api.aiConfig()),
        putProfile: async (id, profile, ack) => decodeAiConfig(await api.aiPutProfile(id, profile, ack)),
        deleteProfile: async (id) => decodeAiConfig(await api.aiDeleteProfile(id)),
        putKey: async (id, key) => decodeAiConfig(await api.aiPutKey(id, key)),
        deleteKey: async (id) => decodeAiConfig(await api.aiDeleteKey(id)),
        check: async (id) => decodeDiscovery(await slow.aiCheckProfile(id)),
        discover: async (input) => decodeDiscovery(await slow.aiDiscover(input)),
        setDefault: async (id) => decodeAiConfig(await api.aiSetDefault(id)),
        openSession: async (profile) => decodeSession(await slow.aiOpenSession(profile)),
        send: async (sessionId, text, attachments) => decodeTurn(await api.aiSendMessage(sessionId, text, attachments)),
        // A 20 MB PDF takes a while to read: the slow client.
        attach: async (sessionId, name, bytes) => decodeAttachment(await slow.aiAttach(sessionId, name, bytes)),
        events: async (sessionId, after, signal) => {
            const poll = new LedgelineApi(serverUrl, {timeoutMs: EVENTS_TIMEOUT_MS, signal});
            return decodeEvents(await poll.aiEvents(sessionId, after, EVENTS_WAIT_MS));
        },
        cancel: async (sessionId) => decodeCancelled(await api.aiCancel(sessionId)),
        dataset: async (sessionId, datasetId, offset, limit) => decodeDataset(await api.aiDataset(sessionId, datasetId, offset, limit)),
        proposal: async (sessionId, proposalId) => decodeProposal(await api.aiProposal(sessionId, proposalId)),
        // Approving writes the books: the slow client, like a sync.
        approve: async (sessionId, proposalId, edits) => decodeApprove(await slow.aiApprove(sessionId, proposalId, edits)),
        discard: async (sessionId, proposalId) => decodeProposal(await api.aiDiscard(sessionId, proposalId)),
        sendBack: async (sessionId, proposalId, comment) => decodeTurn(await api.aiSendBack(sessionId, proposalId, comment)),
        changesets: async () => decodeChangesets(await api.aiChangesets()),
        undo: async (changesetId) => decodeUndo(await slow.aiUndo(changesetId)),
        close: async (sessionId) => {
            await api.aiCloseSession(sessionId);
        },
        recipes: async () => decodeRecipes(await api.aiRecipes()),
        saveRecipe: async (session, dataset, name, view) => decodeRecipe(await api.aiSaveRecipe({session, dataset, name, view})),
        renameRecipe: async (id, name) => decodeRecipes(await api.aiRenameRecipe(id, name)),
        deleteRecipe: async (id) => decodeRecipes(await api.aiDeleteRecipe(id)),
        // A report runs hledger: the slow client, like opening a session.
        runRecipe: async (id) => decodeRecipeRun(await slow.aiRunRecipe(id)),
    };
}
