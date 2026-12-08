<!-- Delete a block (`mod+Backspace`): asks first. Cancel has the focus;
     Enter on Delete deletes. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {editor} from "#lib/editor/editor.svelte.js";

    registerKeys({id: "confirm-delete", priority: PRIORITY.overlay, modal: true, bindings: []});
</script>

<div
    class="modal-open modal"
    role="alertdialog"
    aria-modal="true"
    aria-label="Delete the block"
    data-testid="confirm-delete"
    use:dismissible={{onDismiss: () => (editor.confirmDelete = null), trap: true, initial: "[data-cancel]"}}
>
    <div class="modal-box flex max-w-md flex-col gap-3">
        <p>Delete this block? Its snapshot goes with it; prose around it stays.</p>
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control data-cancel onclick={() => (editor.confirmDelete = null)}>Cancel</button>
            <button type="button" class="btn btn-error btn-sm" data-control data-testid="confirm-delete-yes" onclick={() => void editor.confirmDeleteBlock()}>
                Delete
            </button>
        </div>
    </div>
</div>
