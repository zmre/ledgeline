// The assistant routes as one typed interface (plan 49): what the stores call,
// decoded. Each app supplies the live implementation over its own client
// (Ledgeline's is `liveAssistantApi` in web/src/lib/assistant/live.ts); tests
// hand in their own, so nothing above this line knows which it is talking to.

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
