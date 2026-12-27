<!-- The report source (`E`) in CodeMirror: the whole file,
     prose, frontmatter and blocks. mod+s saves over the revision opened
     (a file changed since is refused, never overwritten); Escape closes and
     asks first when there are changes. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {keysText} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {editor, type SourceDraft} from "#lib/editor/editor.svelte.js";
    import CodeEditor from "./CodeEditor.svelte";
    import SaveConflict from "./SaveConflict.svelte";

    let {view}: {view: SourceDraft} = $props();

    registerKeys({
        id: "source-view",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: "mod+s", label: "Save the report's markdown", group: "Report", fields: true, run: () => void editor.saveSourceView()}],
    });
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Report markdown"
    data-testid="source-view"
    use:dismissible={{onDismiss: () => editor.requestCloseSource(), trap: true}}
>
    <div class="modal-box flex h-[90vh] w-11/12 max-w-5xl flex-col gap-2">
        <div class="flex items-center gap-2">
            <h3 class="mr-auto truncate font-semibold">{view.path}</h3>
            <button
                type="button"
                class="btn btn-primary btn-sm"
                data-control
                title={hint("Save", keysText("mod+s"))}
                data-testid="source-save"
                disabled={view.saving}
                onclick={() => void editor.saveSourceView()}
            >
                Save
            </button>
            <button type="button" class="btn btn-sm" data-control title="Close (Escape)" onclick={() => editor.requestCloseSource()}>Close</button>
        </div>
        {#if view.confirmDiscard}
            <div class="flex items-center gap-2 rounded bg-warning/15 px-2 py-1 text-sm" role="alert">
                <span class="mr-auto">Discard your changes? Escape again discards.</span>
                <button type="button" class="btn btn-warning btn-xs" data-control onclick={() => editor.requestCloseSource()}>Discard</button>
                <button type="button" class="btn btn-xs" data-control onclick={() => (view.confirmDiscard = false)}>Keep editing</button>
            </div>
        {/if}
        {#if view.conflict !== null}
            <SaveConflict
                message={view.conflict}
                testid="source-conflict"
                onReload={() => void editor.reloadSource()}
                onCopy={() => void editor.copySource()}
            />
        {/if}
        {#if view.error !== null}<p class="text-sm text-error" role="alert" data-testid="source-save-error">{view.error}</p>{/if}
        <div class="min-h-0 flex-1">
            <CodeEditor bind:value={view.text} label="Report markdown" testid="source-editor" />
        </div>
    </div>
</div>
