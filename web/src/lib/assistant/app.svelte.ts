// Ledgeline's one assistant (plan 49): the shared stores (`#ui/assistant`)
// wired to this app's live client and its journal store.

import {AssistantChat} from "#ui/assistant/chatStore.svelte.js";
import {AssistantStatus} from "#ui/assistant/statusStore.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {liveAssistantApi} from "./live";

/** Whether the assistant exists on the connected engine; the root layout connects it. */
export const assistantStatus = new AssistantStatus(liveAssistantApi);

/** The app's one conversation, on the engine the status store is connected to. */
export const assistantChat = new AssistantChat(
    () => assistantStatus.api,
    () => void assistantStatus.refresh(),
    // The same re-read every other write in the SPA does (`editing.svelte.ts`):
    // forced, so a refresh already in flight from before the write can't stand in for it.
    () => void journal.refresh({force: true})
);
