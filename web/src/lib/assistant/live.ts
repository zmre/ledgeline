// Ledgeline's live `AssistantApi` (plan 49): the shared assistant's routes over
// `LedgelineApi`, which maps the engine's statuses to the shared error classes.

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
} from "#ui/assistant/decode.js";
import {EVENTS_WAIT_MS, type AssistantApi} from "#ui/assistant/api.js";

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
