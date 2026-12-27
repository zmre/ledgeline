<!-- The conversation: header, transcript and input. One component
     for both the side panel and the full view (`/assistant`), over the one
     shared `AssistantChat` store, so switching between them keeps the chat.

     Keyboard: the input takes focus when the panel opens or `mod+j` asks for
     it; Enter sends, Shift+Enter is a new line; Stop is a button beside Send
     while a turn runs. Escape belongs to whatever hosts this (the panel closes
     on it). The profile picker in the header is a plain select, reached by Tab;
     picking another profile starts a new chat on it (asking first when this
     one has messages), never carrying this one over. -->
<script lang="ts">
    import {imeComposing} from "#ui/keys/ime.js";
    import {tick} from "svelte";
    import type {AssistantChat, SwitchPlan} from "../chatStore.svelte";
    import {draftFrom, providerName, TIER_HELP, TIER_LABELS} from "../profiles";
    import type {ChatItem} from "../transcript";
    import type {WireProfile} from "../types";
    import ChangesHistory from "../proposals/ChangesHistory.svelte";
    import AttachmentPreview from "./AttachmentPreview.svelte";
    import ChatItemView from "./ChatItemView.svelte";
    import ProfileSwitchConfirm from "./ProfileSwitchConfirm.svelte";

    let {
        chat,
        profile,
        profiles = [],
        onClose,
        onOpenResults,
        onShowResult,
        heading = "Assistant",
    }: {
        chat: AssistantChat;
        /** The active profile (the session's once one is open). */
        profile: WireProfile | null;
        /** Every profile a chat may use: a picker when there is more than one. */
        profiles?: readonly WireProfile[];
        /** Shown as a close button when given (the panel). */
        onClose?: () => void;
        /** The panel: results live on the full view, so showing one goes there. Absent on the full view itself. */
        onOpenResults?: () => void;
        /** The full view below `lg`, where the results are a tab of their own: a Show switches to it. */
        onShowResult?: () => void;
        heading?: string;
    } = $props();

    let input = $state<HTMLTextAreaElement | null>(null);
    let transcript = $state<HTMLElement | null>(null);

    /** The chat's profile: its session's once open, else the one picked, else the active one. */
    const shown = $derived(chat.session?.profile ?? profiles.find((p) => p.id === chat.profileId) ?? profile);

    // A pick whose profile was removed in Settings goes back to the active one.
    $effect(() => {
        if (profiles.length > 0) chat.keepChoiceWithin(profiles.map((p) => p.id));
    });

    const profileLabel = (p: WireProfile): string => `${p.name} (${p.network === "hosted" ? "hosted" : "local"}, ${TIER_LABELS[p.access]})`;

    /** A switch waiting for the user's yes: the chat has messages. */
    let switching = $state<{to: WireProfile; plan: SwitchPlan} | null>(null);
    let profileSelect = $state<HTMLSelectElement | null>(null);

    function pickProfile(id: string): void {
        const to = profiles.find((p) => p.id === id);
        if (to === undefined || to.id === shown?.id) return;
        const plan = chat.switchPlan();
        if (plan.confirm) switching = {to, plan};
        else chat.switchProfile(to.id);
    }

    function cancelSwitch(): void {
        switching = null;
        // The select shows what was picked; put it back on the chat's profile.
        if (profileSelect !== null && shown !== null) profileSelect.value = shown.id;
    }

    function confirmSwitch(): void {
        if (switching === null) return;
        const id = switching.to.id;
        switching = null;
        chat.switchProfile(id);
    }
    const placeholder = $derived(
        shown?.access === "help" ? "Ask how to do something in Ledgeline or hledger" : "Ask about your books, or how to do something in Ledgeline or hledger"
    );

    // Focus the input whenever a view or a shortcut asks for it.
    $effect(() => {
        void chat.focusRequests;
        void tick().then(() => input?.focus());
    });

    // Keep the newest entry in view while the reader is at the bottom.
    let pinned = true;
    function onScroll(): void {
        if (transcript === null) return;
        pinned = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 48;
    }
    $effect(() => {
        void chat.items;
        if (!pinned || transcript === null) return;
        const el = transcript;
        void tick().then(() => (el.scrollTop = el.scrollHeight));
    });

    const resultCount = $derived(chat.results.views.length);
    /** The books' changes list in place of the transcript. */
    let showChanges = $state(false);

    function show(item: Extract<ChatItem, {kind: "dataset" | "view"}>): void {
        if (item.kind === "dataset") chat.results.openTable(item.sessionId, item.datasetId, item.title);
        else chat.results.open({key: item.key, sessionId: item.sessionId, datasetId: item.datasetId, title: item.title, spec: item.spec});
        onOpenResults?.();
        onShowResult?.();
    }

    /** "Open in results" under a table the model typed: charted as typed, named after its columns. */
    function openTable(header: string[], rows: string[][]): void {
        const named = header.filter((name) => name.trim() !== "");
        chat.results.openAnswerTable(named.length === 0 ? "Table from the answer" : `From the answer: ${named.slice(0, 3).join(", ")}`, header, rows);
        onOpenResults?.();
        onShowResult?.();
    }

    const canSend = $derived(!chat.busy && chat.attachmentsReady && (chat.draft.trim() !== "" || chat.attachments.length > 0));

    async function send(): Promise<void> {
        const text = chat.draft;
        if (!canSend) return;
        chat.draft = "";
        pinned = true;
        const sent = await chat.send(text);
        // Nothing went out (no engine): give the words back.
        if (!sent && chat.draft === "") chat.draft = text;
    }

    // ---- Attachments: the Attach button, drop and paste ----

    /** Which files the picker offers: PDFs, emails, images, text and CSV. */
    const ACCEPT = ".pdf,.eml,.txt,.csv,image/*,application/pdf,message/rfc822,text/plain,text/csv";
    let picker = $state<HTMLInputElement | null>(null);
    let dragging = $state(false);
    let previewing = $state<string | null>(null);
    const previewed = $derived(chat.attachments.find((a) => a.key === previewing) ?? null);
    /** Who a hosted model is, for "Send to …". */
    const provider = $derived(shown !== null && shown.network === "hosted" ? providerName(draftFrom(shown)) : null);

    function attachFiles(list: FileList | null | undefined): void {
        const files = list === null || list === undefined ? [] : [...list];
        if (files.length > 0) void chat.attach(files);
    }

    function openPreview(key: string): void {
        previewing = key;
        chat.markSeen(key);
    }

    function onDrop(event: DragEvent): void {
        dragging = false;
        if ((event.dataTransfer?.files.length ?? 0) === 0) return;
        event.preventDefault();
        attachFiles(event.dataTransfer?.files);
    }

    function onPaste(event: ClipboardEvent): void {
        const files = event.clipboardData?.files;
        if (files === undefined || files.length === 0) return;
        event.preventDefault();
        attachFiles(files);
    }

    const KIND_LABELS = {pdf: "PDF", email: "Email", image: "Image", text: "Text"} as const;

    function onKeydown(event: KeyboardEvent): void {
        if (event.key !== "Enter" || event.shiftKey || imeComposing(event) || event.altKey || event.ctrlKey || event.metaKey) return;
        event.preventDefault();
        void send();
    }
</script>

<section
    class="relative flex h-full min-h-0 flex-col {dragging ? 'outline-2 outline-primary outline-dashed' : ''}"
    aria-label="Assistant"
    data-testid="assistant-chat"
    ondragover={(event) => {
        if (event.dataTransfer?.types.includes("Files") === true) {
            event.preventDefault();
            dragging = true;
        }
    }}
    ondragleave={() => (dragging = false)}
    ondrop={onDrop}
>
    <header class="flex flex-wrap items-center gap-2 border-b border-base-content/10 px-3 py-2">
        <h2 class="font-semibold">{heading}</h2>
        {#if shown !== null}
            {#if profiles.length > 1}
                <select
                    bind:this={profileSelect}
                    class="select max-w-48 select-xs"
                    aria-label="Profile for this chat"
                    title="Picking another profile starts a new chat on it"
                    value={shown.id}
                    onchange={(event) => pickProfile(event.currentTarget.value)}
                    data-testid="chat-profile"
                >
                    {#each profiles as p (p.id)}
                        <option value={p.id}>{profileLabel(p)}</option>
                    {/each}
                </select>
            {:else}
                <span class="truncate text-sm text-muted" title={shown.model}>{shown.name}</span>
            {/if}
            {#if shown.network === "hosted"}
                <span class="badge badge-outline badge-sm badge-warning" title="A third-party service: your messages leave this machine">hosted</span>
            {:else}
                <span class="badge badge-outline badge-sm" title="On this machine or your network">local</span>
            {/if}
            <span class="badge badge-ghost badge-sm" title={TIER_HELP[shown.access]}>{TIER_LABELS[shown.access]}</span>
        {/if}
        <span class="ml-auto flex items-center gap-1">
            <button
                type="button"
                class="btn btn-ghost btn-xs {showChanges ? 'btn-active' : ''}"
                aria-pressed={showChanges}
                title="Changes the assistant made to these books, with Undo"
                onclick={() => (showChanges = !showChanges)}
                data-testid="chat-changes-toggle"
            >
                Changes
            </button>
            <button type="button" class="btn btn-primary btn-xs" onclick={() => chat.newChat()} disabled={chat.items.length === 0 && chat.session === null}>
                New chat
            </button>
            {#if onClose !== undefined}
                <button type="button" class="btn btn-circle btn-ghost btn-xs" aria-label="Close the assistant" title="Close" onclick={onClose}>✕</button>
            {/if}
        </span>
    </header>

    {#if onOpenResults !== undefined && resultCount > 0}
        <p class="border-b border-base-content/10 px-3 py-1 text-sm" data-testid="chat-results-link">
            <button type="button" class="link" onclick={onOpenResults}>{resultCount} {resultCount === 1 ? "result" : "results"} — open full view</button>
        </p>
    {/if}

    {#if showChanges}
        <div class="flex min-h-0 grow flex-col gap-3 overflow-y-auto px-3 py-3" data-testid="chat-changes">
            <div>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => (showChanges = false)}>Back to the conversation</button>
            </div>
            <ChangesHistory proposals={chat.proposals} />
        </div>
    {/if}

    <div
        class="flex min-h-0 grow flex-col gap-3 overflow-y-auto px-3 py-3 {showChanges ? 'hidden' : ''}"
        bind:this={transcript}
        onscroll={onScroll}
        aria-live="polite"
        data-testid="chat-transcript"
    >
        {#if chat.items.length === 0}
            <p class="text-sm text-muted">{placeholder}.</p>
        {/if}
        {#each chat.items as item (item.key)}
            <ChatItemView {item} profile={shown} onShow={show} onTable={openTable} {chat} />
        {/each}
        {#if chat.busy}
            <p class="flex items-center gap-2 text-sm text-muted" data-testid="chat-busy"><span class="loading loading-xs loading-dots"></span>Working</p>
        {/if}
    </div>

    {#if chat.attachments.length > 0 || chat.attachError !== null}
        <div class="flex flex-col gap-1 border-t border-base-content/10 px-3 pt-2" data-testid="chat-attachments">
            {#if chat.attachments.length > 0}
                <ul class="flex flex-wrap gap-1" aria-label="Attached to the next message">
                    {#each chat.attachments as attachment (attachment.key)}
                        <li
                            class="flex items-center rounded-box border border-base-content/15 text-xs"
                            data-testid="attachment-chip"
                            data-seen={String(attachment.seen)}
                        >
                            <button
                                type="button"
                                class="flex items-center gap-1 px-2 py-1"
                                disabled={attachment.wire === null}
                                title={attachment.wire === null ? "Reading the file" : "See exactly what will be sent"}
                                onclick={() => openPreview(attachment.key)}
                            >
                                {#if attachment.wire === null}
                                    <span class="loading loading-xs loading-spinner"></span>
                                {:else}
                                    <span class="badge badge-ghost badge-xs">{KIND_LABELS[attachment.wire.kind]}</span>
                                {/if}
                                <span class="max-w-48 truncate">{attachment.name}</span>
                                {#if provider !== null && attachment.wire !== null && !attachment.seen}<span class="text-warning-content">
                                        not yet seen
                                    </span>{/if}
                            </button>
                            <button
                                type="button"
                                class="btn btn-circle btn-ghost btn-xs"
                                aria-label="Remove {attachment.name}"
                                onclick={() => chat.removeAttachment(attachment.key)}
                                data-testid="attachment-remove"
                            >
                                ✕
                            </button>
                        </li>
                    {/each}
                </ul>
            {/if}
            {#if chat.unseen.length > 0 && provider !== null}
                <p class="flex flex-wrap items-center gap-2 text-xs" data-testid="attachment-gate">
                    Open each attachment to see what will be sent to {provider}, or confirm it.
                    <button type="button" class="btn btn-outline btn-xs" onclick={() => chat.confirmAll()} data-testid="attachment-confirm">
                        Send to {provider}
                    </button>
                </p>
            {/if}
            {#if chat.attachError !== null}
                <p class="flex items-start gap-2 text-sm text-error-text" role="alert" data-testid="attachment-error">
                    <span class="grow">{chat.attachError}</span>
                    <button type="button" class="btn btn-ghost btn-xs" onclick={() => chat.clearAttachError()}>Dismiss</button>
                </p>
            {/if}
        </div>
    {/if}

    <form
        class="flex items-end gap-2 border-t border-base-content/10 px-3 py-2"
        onsubmit={(event) => {
            event.preventDefault();
            void send();
        }}
    >
        <textarea
            bind:this={input}
            bind:value={chat.draft}
            class="textarea min-h-10 grow resize-none textarea-sm"
            rows="2"
            {placeholder}
            aria-label="Message to the assistant"
            onkeydown={onKeydown}
            onpaste={onPaste}
            data-testid="chat-input"></textarea>
        <input
            bind:this={picker}
            type="file"
            class="hidden"
            accept={ACCEPT}
            multiple
            tabindex="-1"
            aria-hidden="true"
            onchange={(event) => {
                attachFiles(event.currentTarget.files);
                event.currentTarget.value = "";
            }}
            data-testid="chat-file-input"
        />
        <span class="flex flex-col gap-1">
            {#if chat.busy}
                <button type="button" class="btn btn-outline btn-sm" onclick={() => void chat.cancel()} data-testid="chat-stop">Stop</button>
            {/if}
            <button
                type="button"
                class="btn btn-ghost btn-sm"
                onclick={() => picker?.click()}
                title="Attach a PDF, email, image or text file"
                data-testid="chat-attach"
            >
                Attach
            </button>
            <button type="submit" class="btn btn-primary btn-sm" disabled={!canSend} data-testid="chat-send">Send</button>
        </span>
    </form>

    {#if previewed !== null}
        <AttachmentPreview attachment={previewed} {provider} onClose={() => (previewing = null)} />
    {/if}

    {#if switching !== null}
        <ProfileSwitchConfirm to={switching.to} from={shown} plan={switching.plan} onConfirm={confirmSwitch} onCancel={cancelSwitch} />
    {/if}
</section>
