<!-- What the last `E` did: "Opened invoices/… .md at line 1." for a few
     seconds, or the engine's reason it didn't until dismissed. Mounted once,
     in the layout, so every page's `E` says it the same way. -->
<script lang="ts">
    import {editorNotice} from "#lib/externalEditor.svelte.js";

    const notice = $derived(editorNotice.current);
</script>

{#if notice !== null}
    <div class="toast toast-end z-30" data-testid="external-editor-notice">
        <div class="alert max-w-md {notice.tone === 'error' ? 'alert-error' : 'alert-info'}" role={notice.tone === "error" ? "alert" : "status"}>
            <span class="grow break-words">{notice.text}</span>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => editorNotice.dismiss()}>Dismiss</button>
        </div>
    </div>
{/if}
