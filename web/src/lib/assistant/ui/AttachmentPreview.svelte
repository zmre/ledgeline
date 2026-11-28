<!-- Exactly what an attachment sends (plan 49 §8): the text the engine
     extracted, its notes, and for an image the picture itself, drawn from the
     local file as a `data:` URL (never a remote address). For a
     third-party model this is what the user must see before sending. A modal
     on the app's dismissible rule: Escape or Close, focus trapped, and back to
     the chip afterwards. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import type {PendingAttachment} from "../chatStore.svelte";

    let {attachment, provider, onClose}: {attachment: PendingAttachment; provider: string | null; onClose: () => void} = $props();

    const KIND_LABELS = {pdf: "PDF", email: "Email", image: "Image", text: "Text"} as const;

    // The picture comes from the file on this machine, read into a `data:` URL:
    // the desktop shell's CSP allows `img-src 'self' data:` and not `blob:`, and
    // either way nothing is fetched from anywhere.
    let imageUrl = $state<string | null>(null);
    $effect(() => {
        if (attachment.wire?.image !== true) return;
        let live = true;
        const reader = new FileReader();
        reader.onload = () => {
            if (live && typeof reader.result === "string" && reader.result.startsWith("data:image/")) imageUrl = reader.result;
        };
        reader.readAsDataURL(attachment.file);
        return () => {
            live = false;
            reader.abort();
        };
    });
</script>

<div
    class="modal modal-open"
    role="dialog"
    aria-modal="true"
    aria-label="What {attachment.name} sends"
    data-testid="attachment-preview"
    use:dismissible={{onDismiss: onClose, trap: true}}
>
    <div class="modal-box flex max-w-3xl flex-col gap-3">
        <h3 class="flex flex-wrap items-center gap-2 font-semibold">
            <span class="break-all">{attachment.name}</span>
            {#if attachment.wire !== null}<span class="badge badge-ghost badge-sm">{KIND_LABELS[attachment.wire.kind]}</span>{/if}
        </h3>
        <p class="text-sm text-muted">
            {#if provider !== null}
                This is exactly what will be sent to {provider}, a third-party service.
            {:else}
                This is exactly what the assistant will read.
            {/if}
            It was read on this computer.
        </p>
        {#if attachment.wire !== null}
            {#if attachment.wire.notes.length > 0}
                <ul class="list-disc pl-5 text-sm" data-testid="attachment-notes">
                    {#each attachment.wire.notes as note, i (i)}<li>{note}</li>{/each}
                </ul>
            {/if}
            {#if attachment.wire.image}
                {#if imageUrl !== null}
                    <img src={imageUrl} alt={attachment.name} class="max-h-96 self-start rounded-box object-contain" data-testid="attachment-image" />
                {/if}
            {:else}
                <pre class="max-h-[60vh] overflow-auto rounded-box bg-base-200 p-2 text-xs whitespace-pre-wrap" data-testid="attachment-text">{attachment.wire
                        .text}</pre>
            {/if}
        {/if}
        <div class="modal-action mt-0">
            <button type="button" class="btn btn-sm" onclick={onClose}>Close</button>
        </div>
    </div>
    <button type="button" class="modal-backdrop" aria-label="Close" onclick={onClose}>close</button>
</div>
