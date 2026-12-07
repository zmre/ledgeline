<!-- Confirm starting over on another profile (plan 49 §13): the chat has
     messages, and switching never carries them to the other model. A modal on
     the app's dismissible rule: focus starts on the confirm button, so Enter
     switches and Escape keeps the chat; focus goes back to the picker after. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import type {SwitchPlan} from "../chatStore.svelte";
    import type {WireProfile} from "../types";

    let {to, from, plan, onConfirm, onCancel}: {to: WireProfile; from: WireProfile | null; plan: SwitchPlan; onConfirm: () => void; onCancel: () => void} =
        $props();
</script>

<div
    class="modal-open modal"
    role="alertdialog"
    aria-modal="true"
    aria-labelledby="profile-switch-title"
    aria-describedby="profile-switch-body"
    data-testid="profile-switch-confirm"
    use:dismissible={{onDismiss: onCancel, trap: true, initial: "[data-confirm]"}}
>
    <div class="modal-box flex max-w-md flex-col gap-3">
        <h3 id="profile-switch-title" class="font-semibold">Start a new chat on {to.name}?</h3>
        <div id="profile-switch-body" class="flex flex-col gap-2 text-sm">
            <p>
                This conversation isn't sent to {to.name}{from === null ? "" : `; it ends here, with ${from.name}`}. Changes it proposed and you haven't
                approved are dropped, as with New chat.
            </p>
            {#if plan.prefill !== null}
                <p>Your last message will be in the box, unsent, so you can send it again.</p>
            {/if}
            {#if plan.attachments}
                <p data-testid="profile-switch-attachments">Attached files aren't carried over. Attach them again if you need them.</p>
            {/if}
        </div>
        <div class="modal-action mt-0">
            <button type="button" class="btn btn-sm" onclick={onCancel}>Keep this chat</button>
            <button type="button" class="btn btn-primary btn-sm" data-confirm onclick={onConfirm} data-testid="profile-switch-ok">New chat on {to.name}</button>
        </div>
    </div>
    <button type="button" class="modal-backdrop" aria-label="Keep this chat" onclick={onCancel}>close</button>
</div>
