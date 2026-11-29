// The assistant conversation (plan 49): one per app session, memory only
// (A4), shared by the side panel and the full-width view so either shows the
// same chat.
//
// # Turns and polling
//
// Sending posts the message and then long-polls the session's events
// (`?after=N&wait=25000`) for as long as a turn is running AND someone is
// looking (the panel is open or the full view is mounted: `watch()`). It
// always polls at least once after sending. Closing the panel stops polling;
// opening it again picks up where it left off, from the last `next`.
//
// # Sessions
//
// A session opens lazily on the first message, since opening one may make the
// engine ask the model server what it serves. The engine drops sessions when
// the assistant's settings change; a send that finds its session gone (404)
// or stale ("settings changed", 409) opens a new one, says the conversation
// was restarted, and sends again. Nothing is saved anywhere.
//
// # Profiles
//
// A chat is bound to one profile: the one picked in its header (`profileId`),
// or the active profile when none was picked. Picking another never carries
// the conversation over (a transcript built at Read or Propose on a local
// model must never reach a hosted one): `switchProfile` starts a new chat on
// it, with the last message put back in the input, unsent. The pick stays
// for later New chats until the app quits; it is never saved.

import {ConflictError, NotFoundError} from "#lib/api/native.js";
import type {AssistantApi} from "./api";
import {AssistantProposals} from "./proposals/store.svelte";
import {SavedReports} from "./results/savedReports.svelte";
import {AssistantResults} from "./results/store.svelte";
import {journal} from "#lib/stores/journal.svelte.js";
import {assistantStatus} from "./statusStore.svelte";
import {applyEvents, sentence, withProposal, type AttachedFile, type ChatItem} from "./transcript";
import type {WireAttachment, WireSession} from "./types";

/** Shown when the engine dropped the conversation (its settings changed, or the engine restarted) and a new one took over. */
export const RESTARTED_NOTICE = "This is a new conversation: the assistant's settings changed or Ledgeline restarted. It won't see the messages above.";
/** Shown when a poll finds the conversation gone. */
export const ENDED_NOTICE = "This conversation ended. Your next message starts a new one.";

/** A file for the next message. `wire` is null while it uploads. */
export interface PendingAttachment {
    key: string;
    name: string;
    image: boolean;
    /** The local file: the preview shows an image from it, never from a URL. */
    file: Blob;
    wire: WireAttachment | null;
    /** Its preview was opened (or sending it confirmed): required for a hosted model. */
    seen: boolean;
}

/** The message sent when the user attached files and wrote nothing. */
export const ATTACHED_ONE = "See the attached file.";
export const ATTACHED_MANY = "See the attached files.";
/** Said when an image is attached for a model that can't read images. */
export const NO_VISION = "This model doesn't read images. Attach a PDF or text instead, or use a model that reads images.";
/** Said when a restart dropped the conversation the attachments belonged to. */
export const ATTACHMENTS_LOST = "The conversation restarted, so its attachments are gone. Attach the files again.";

const IMAGE_EXTENSIONS = /\.(png|jpe?g|gif|webp|heic|heif|bmp|tiff?)$/i;
/** Whether a picked file is an image (by type, or by name when the type is unknown). */
export const isImageFile = (file: {type: string; name: string}): boolean => file.type.startsWith("image/") || IMAGE_EXTENSIONS.test(file.name);

/** What switching the profile would drop: the UI asks first when there is anything. */
export interface SwitchPlan {
    /** The chat has messages or files: confirm before starting over. */
    confirm: boolean;
    /** Put in the input of the new chat, unsent (null: nothing to put). */
    prefill: string | null;
    /** Files went with the chat (sent or waiting): they aren't carried over. */
    attachments: boolean;
}

/** Polls that fail in a row before the chat gives up and says so. */
const MAX_POLL_FAILURES = 3;

const messageOf = (error: unknown): string => sentence(error instanceof Error ? error.message : String(error));

/** A send that should transparently retry on a fresh session. */
const isStaleSession = (error: unknown): boolean =>
    error instanceof NotFoundError || (error instanceof ConflictError && /settings changed/i.test(error.message));

export class AssistantChat {
    /** The transcript, oldest first. */
    items = $state.raw<ChatItem[]>([]);
    /** A message is being sent or a turn is running. */
    busy = $state(false);
    /** The side panel is open. */
    panelOpen = $state(false);
    /** The input's text, shared by the panel and the full view. */
    draft = $state("");
    /** Files for the next message (WP9): uploading (`wire` null) or extracted. */
    attachments = $state.raw<PendingAttachment[]>([]);
    /** Why the last attach failed, in the engine's words. */
    attachError = $state<string | null>(null);
    /** The engine's session, once the first message opened one. */
    session = $state.raw<WireSession | null>(null);
    /** The profile picked for this chat and the next ones (memory only); null: the active profile. */
    profileId = $state<string | null>(null);
    /** Bumped to ask whichever chat view is showing to focus its input. */
    focusRequests = $state(0);
    /** The results pane's tabs and datasets (WP5): cleared with the chat. */
    readonly results: AssistantResults;
    /** Saved reports (§6.3): kept by the engine, so not cleared with the chat; a run opens a results tab. */
    readonly reports: SavedReports;
    /** Proposal cards' details and actions, and the books' undo history (WP6–7). */
    readonly proposals: AssistantProposals;

    readonly #getApi: () => AssistantApi | null;
    readonly #onSettingsChanged: () => void;
    #after = 0;
    #watchers = 0;
    #polling = false;
    #abort: AbortController | null = null;
    #epoch = 0;
    #localKeys = 0;

    /**
     * `onBooksChanged` runs after the assistant wrote to or restored the books
     * (an approved proposal, an undo): the app re-reads the journal there.
     */
    constructor(getApi: () => AssistantApi | null, onSettingsChanged: () => void = () => {}, onBooksChanged: () => void = () => {}) {
        this.#getApi = getApi;
        this.#onSettingsChanged = onSettingsChanged;
        this.results = new AssistantResults(getApi);
        this.reports = new SavedReports(getApi, this.results);
        this.proposals = new AssistantProposals({
            getApi,
            onProposal: (sessionId, proposal) => (this.items = withProposal(this.items, sessionId, proposal)),
            onTurnStarted: () => this.#turnStarted(),
            onBooksChanged,
        });
    }

    /** A turn the engine started for us (a proposal sent back): follow it as after a send. */
    #turnStarted(): void {
        this.busy = true;
        void this.#pump(true);
    }

    openPanel(): void {
        this.panelOpen = true;
        this.focusRequests += 1;
    }
    closePanel(): void {
        this.panelOpen = false;
    }
    togglePanel(): void {
        if (this.panelOpen) this.closePanel();
        else this.openPanel();
    }
    requestFocus(): void {
        this.focusRequests += 1;
    }

    /**
     * A view is showing the chat: poll while a turn runs. Returns the
     * matching "stopped showing" (an `$effect` cleanup).
     */
    watch(): () => void {
        this.#watchers += 1;
        void this.#pump();
        let done = false;
        return () => {
            if (done) return;
            done = true;
            this.#watchers -= 1;
            if (this.#watchers === 0) this.#abort?.abort();
        };
    }

    #push(item: ChatItem): void {
        this.items = [...this.items, item];
    }
    #localKey(): string {
        this.#localKeys += 1;
        return `local-${this.#localKeys}`;
    }
    #notice(text: string): void {
        this.#push({key: this.#localKey(), kind: "notice", text});
    }
    #error(message: string): void {
        this.#push({key: this.#localKey(), kind: "error", message});
    }

    async #ensureSession(api: AssistantApi): Promise<WireSession> {
        if (this.session !== null) return this.session;
        const session = await api.openSession(this.profileId ?? undefined);
        this.session = session;
        this.#after = 0;
        return session;
    }

    #forgetSession(): void {
        this.#abort?.abort();
        this.session = null;
        this.#after = 0;
    }

    /** Send `text`. False when nothing was sent (empty, busy, or no engine). */
    async send(text: string): Promise<boolean> {
        if (this.busy || !this.attachmentsReady) return false;
        const ready = this.attachments.filter((a) => a.wire !== null);
        const message = text.trim() !== "" ? text.trim() : ready.length === 0 ? "" : ready.length === 1 ? ATTACHED_ONE : ATTACHED_MANY;
        if (message === "") return false;
        const api = this.#getApi();
        if (api === null) {
            this.#error("Ledgeline isn't connected to its engine.");
            return false;
        }
        const ids = ready.map((a) => (a.wire as WireAttachment).id);
        const files: AttachedFile[] = ready.map((a) => ({name: (a.wire as WireAttachment).name, image: (a.wire as WireAttachment).image}));
        const epoch = this.#epoch;
        const key = this.#localKey();
        this.#push({key, kind: "user", text: message, turn: null, ...(files.length > 0 ? {attachments: files} : {})});
        this.busy = true;
        try {
            let session = await this.#ensureSession(api);
            let turn: number;
            try {
                turn = await api.send(session.id, message, ids);
            } catch (error) {
                if (!isStaleSession(error)) throw error;
                this.#forgetSession();
                this.#onSettingsChanged();
                this.#notice(RESTARTED_NOTICE);
                if (ids.length > 0) {
                    // Attachments belong to the conversation that took them: the new one has none.
                    this.attachments = [];
                    this.busy = false;
                    this.attachError = ATTACHMENTS_LOST;
                    return false;
                }
                session = await this.#ensureSession(api);
                turn = await api.send(session.id, message);
            }
            if (epoch !== this.#epoch) return true;
            this.items = this.items.map((item) => (item.key === key && item.kind === "user" ? {...item, turn} : item));
            // Sent: those chips go with the message.
            this.attachments = this.attachments.filter((a) => !ready.includes(a));
            this.attachError = null;
            void this.#pump(true);
            return true;
        } catch (error) {
            if (epoch !== this.#epoch) return false;
            this.busy = false;
            this.#error(messageOf(error));
            return false;
        }
    }

    // ---- Attachments (plan 49 §8) ---------------------------------------

    /** The session's model is a third-party service: attachments must be seen before they're sent. */
    get hosted(): boolean {
        // Attachments exist only once a session does (attaching opens one), so the session's profile decides.
        return this.session?.profile.network === "hosted";
    }

    /** Chips still to be opened (or confirmed) before a hosted model may be sent them. */
    get unseen(): PendingAttachment[] {
        return this.hosted ? this.attachments.filter((a) => a.wire !== null && !a.seen) : [];
    }

    /** Nothing is uploading, and with a hosted model every chip has been seen. */
    get attachmentsReady(): boolean {
        return this.attachments.every((a) => a.wire !== null) && this.unseen.length === 0;
    }

    /**
     * Upload files for the next message. Opens the conversation first (an
     * attachment belongs to one). An image for a model that doesn't read
     * images is refused here, before upload; anything the engine refuses is
     * said in its own words.
     */
    async attach(files: readonly File[]): Promise<void> {
        if (files.length === 0) return;
        const api = this.#getApi();
        if (api === null) {
            this.attachError = "Ledgeline isn't connected to its engine.";
            return;
        }
        this.attachError = null;
        const epoch = this.#epoch;
        let session: WireSession;
        try {
            session = await this.#ensureSession(api);
        } catch (error) {
            this.attachError = messageOf(error);
            return;
        }
        await Promise.all(
            files.map(async (file) => {
                if (isImageFile(file) && !session.capabilities.vision) {
                    this.attachError = NO_VISION;
                    return;
                }
                const key = this.#localKey();
                this.attachments = [...this.attachments, {key, name: file.name, image: isImageFile(file), file, wire: null, seen: false}];
                try {
                    const wire = await api.attach(session.id, file.name, file);
                    if (epoch !== this.#epoch) return;
                    this.attachments = this.attachments.map((a) => (a.key === key ? {...a, name: wire.name, image: wire.image, wire} : a));
                } catch (error) {
                    if (epoch !== this.#epoch) return;
                    this.attachments = this.attachments.filter((a) => a.key !== key);
                    // The engine's sentence, as it said it ("this PDF has no text layer…").
                    this.attachError = error instanceof Error ? error.message : String(error);
                }
            })
        );
    }

    /** Take a chip off the next message (the engine keeps the file; it just isn't sent). */
    removeAttachment(key: string): void {
        this.attachments = this.attachments.filter((a) => a.key !== key);
    }

    /** The user opened a chip's preview: they have seen what will be sent. */
    markSeen(key: string): void {
        this.attachments = this.attachments.map((a) => (a.key === key ? {...a, seen: true} : a));
    }

    /** The user confirmed sending every chip to the hosted service without opening each. */
    confirmAll(): void {
        this.attachments = this.attachments.map((a) => (a.wire === null ? a : {...a, seen: true}));
    }

    clearAttachError(): void {
        this.attachError = null;
    }

    /** Stop the running turn. The engine's `turnEnd` event says when it has. */
    async cancel(): Promise<void> {
        const api = this.#getApi();
        const session = this.session;
        if (api === null || session === null || !this.busy) return;
        try {
            await api.cancel(session.id);
        } catch (error) {
            this.#error(messageOf(error));
        }
    }

    /** Start over: forget the transcript and close the engine's session. */
    newChat(): void {
        this.#epoch += 1;
        const api = this.#getApi();
        const session = this.session;
        this.#forgetSession();
        this.items = [];
        this.attachments = [];
        this.attachError = null;
        this.results.clear();
        this.proposals.clear();
        this.busy = false;
        this.draft = "";
        if (api !== null && session !== null) void api.close(session.id).catch(() => {});
        this.requestFocus();
    }

    /** What `switchProfile` would drop and put back, for the confirm step. */
    switchPlan(): SwitchPlan {
        const users = this.items.filter((item) => item.kind === "user");
        const last = users.at(-1);
        // An unsent draft is what the user is about to send: it stays. Else the
        // last message, unless it was only the "see the attached file" stand-in.
        const draft = this.draft.trim() !== "" ? this.draft : null;
        const lastText = last === undefined || last.text === ATTACHED_ONE || last.text === ATTACHED_MANY ? null : last.text;
        return {
            confirm: this.items.length > 0 || this.attachments.length > 0,
            prefill: draft ?? lastText,
            attachments: this.attachments.length > 0 || users.some((item) => (item.attachments?.length ?? 0) > 0),
        };
    }

    /**
     * Start a new chat on profile `id`. Nothing of this chat goes to it: New
     * chat's reset (the engine's session closed, its open proposals with it),
     * then the last message (or the unsent draft) back in the input, unsent.
     */
    switchProfile(id: string): void {
        const {prefill} = this.switchPlan();
        this.newChat();
        this.profileId = id;
        if (prefill !== null) this.draft = prefill;
    }

    /** Forget a pick that is no longer offered (its profile was removed): back to the active profile. */
    keepChoiceWithin(ids: readonly string[]): void {
        if (this.profileId !== null && !ids.includes(this.profileId)) this.profileId = null;
    }

    /** The assistant went away (turned off, another engine): close the panel and drop the chat. */
    shutDown(): void {
        this.closePanel();
        if (this.session !== null || this.items.length > 0) this.newChat();
    }

    async #pump(afterSend = false): Promise<void> {
        if (this.#polling || (this.#watchers === 0 && !afterSend)) return;
        const api = this.#getApi();
        if (api === null) return;
        this.#polling = true;
        const epoch = this.#epoch;
        let failures = 0;
        let first = afterSend;
        try {
            while (epoch === this.#epoch && this.session !== null && this.busy && (this.#watchers > 0 || first)) {
                first = false;
                const session = this.session;
                const abort = new AbortController();
                this.#abort = abort;
                let answer;
                try {
                    answer = await api.events(session.id, this.#after, abort.signal);
                } catch (error) {
                    if (abort.signal.aborted || epoch !== this.#epoch) break;
                    if (error instanceof NotFoundError) {
                        this.session = null;
                        this.#after = 0;
                        this.busy = false;
                        this.#notice(ENDED_NOTICE);
                        break;
                    }
                    failures += 1;
                    if (failures >= MAX_POLL_FAILURES) {
                        this.busy = false;
                        this.#error(`Lost touch with the assistant: ${messageOf(error)}`);
                        break;
                    }
                    await new Promise((resolve) => setTimeout(resolve, 1000 * failures));
                    continue;
                }
                if (epoch !== this.#epoch || this.session?.id !== session.id) break;
                failures = 0;
                this.items = applyEvents(this.items, answer.events, session.id);
                // Each view the model asked for opens a results tab, the newest showing.
                for (const event of answer.events) {
                    if (event.type === "view") {
                        this.results.open({
                            key: `${session.id}-${event.seq}`,
                            sessionId: session.id,
                            datasetId: event.dataset,
                            title: event.title,
                            spec: event.spec,
                        });
                    }
                }
                this.#after = answer.next;
                this.busy = answer.busy;
            }
        } finally {
            this.#polling = false;
            this.#abort = null;
        }
        // Someone started watching while the last poll was out: carry on for them.
        if (epoch === this.#epoch && this.busy && this.#watchers > 0 && this.session !== null) void this.#pump();
    }
}

/** The app's one conversation, on the engine the status store is connected to. */
export const assistantChat = new AssistantChat(
    () => assistantStatus.api,
    () => void assistantStatus.refresh(),
    // The same re-read every other write in the SPA does (`editing.svelte.ts`):
    // forced, so a refresh already in flight from before the write can't stand in for it.
    () => void journal.refresh({force: true})
);
