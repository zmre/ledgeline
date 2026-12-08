// Reporter's one assistant (plan 57 phase 8): the shared stores
// (`#ui/assistant`) wired to Reporter's live client and its app store.

import {AssistantChat} from "#ui/assistant/chatStore.svelte.js";
import {AssistantStatus} from "#ui/assistant/statusStore.svelte.js";
import {app, type ReporterApp} from "#lib/app.svelte.js";
import {reporterAssistantApi} from "./live";

/**
 * After an approved proposal or an undo wrote files: re-read the folder's
 * reports and the report shown, and tell the frame, as a change on disk
 * does. The watcher's own event follows; reading twice is harmless.
 */
export function booksChanged(target: Pick<ReporterApp, "onChange">): void {
    target.onChange([]);
}

/** "Open report" on an applied block or report proposal: show it, the panel stays open. */
export function openReport(target: Pick<ReporterApp, "open">, path: string): void {
    target.open(path);
}

/** Whether the assistant exists on this server; the layout connects it. */
export const assistantStatus = new AssistantStatus(reporterAssistantApi);

/** The app's one conversation. */
export const assistantChat = new AssistantChat(
    () => assistantStatus.api,
    () => void assistantStatus.refresh(),
    () => booksChanged(app)
);
assistantChat.onOpenReport = (path) => openReport(app, path);
