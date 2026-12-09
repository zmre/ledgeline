<!-- Args files a write stopped using that nothing else in the folder names.
     A save never deletes one: this notice offers Delete (the server checks
     again) or keeps the file (×). Not modal and not auto-dismissed: its
     buttons are in the Tab order until the user answers. -->
<script lang="ts">
    import {editor} from "#lib/editor/editor.svelte.js";
</script>

{#if editor.unusedArgs.length > 0}
    <div class="toast toast-center z-40" role="region" aria-label="Args files no longer used" data-testid="unused-args">
        {#each editor.unusedArgs as path (path)}
            <div class="alert flex items-center gap-2 alert-info" data-testid="unused-args-notice">
                <span><code>{path}</code> is no longer used</span>
                <button
                    type="button"
                    class="btn btn-error btn-sm"
                    data-control
                    data-testid="unused-args-delete"
                    onclick={() => void editor.deleteUnusedArgs(path)}
                >
                    Delete
                </button>
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    data-control
                    aria-label="Keep {path}"
                    title="Keep it"
                    data-testid="unused-args-keep"
                    onclick={() => editor.keepUnusedArgs(path)}
                >
                    ×
                </button>
            </div>
        {/each}
    </div>
{/if}
