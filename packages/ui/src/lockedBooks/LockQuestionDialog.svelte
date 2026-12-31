<!-- Lock Books can't lock yet: something isn't saved, or another program has
     the books open. Escape and the backdrop leave them unlocked. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {whatToClose, whyBusy} from "./lockedBooks.js";
    import type {LockedBooks, LockQuestion} from "./store.svelte.js";

    let {store, question}: {store: LockedBooks; question: LockQuestion} = $props();

    registerKeys({id: "lock-books-question", priority: PRIORITY.overlay, modal: true, bindings: []});

    const uid = $props.id();
    const canSave = $derived(question.kind === "unsaved" && question.edits.every((edit) => edit.save !== undefined));
    let saving = $state(false);
    const stay = (): void => {
        if (!saving && !store.working) store.keepOpen();
    };
    async function save(): Promise<void> {
        saving = true;
        await store.saveAndLock().finally(() => (saving = false));
    }
</script>

<!-- Over whatever is open: the question may be about it. -->
<div class="modal-open modal z-[1900]" role="presentation">
    <div
        class="modal-box flex max-w-md flex-col gap-3"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="{uid}-title"
        aria-describedby="{uid}-body"
        data-testid="lock-question"
        use:dismissible={{onDismiss: stay, trap: true, initial: "[data-primary]"}}
    >
        <h2 id="{uid}-title" class="text-lg font-semibold">
            {question.kind === "unsaved" ? "Save your changes before locking?" : "These books can’t be locked yet"}
        </h2>
        <div id="{uid}-body" class="flex flex-col gap-1 text-sm">
            {#if question.kind === "unsaved"}
                <p>This isn’t saved, and would be lost:</p>
                <ul class="list-disc pl-5">
                    {#each question.edits as edit (edit)}
                        <li>{edit.what}</li>
                    {/each}
                </ul>
            {:else if question.kind === "busy"}
                {#each whyBusy(question.holders) as sentence (sentence)}
                    <p class="break-words">{sentence}</p>
                {/each}
                <p>{whatToClose(question.holders)}</p>
            {:else}
                <p>{question.message}</p>
            {/if}
        </div>
        <div class="modal-action mt-0 flex-wrap">
            {#if question.kind === "unsaved"}
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onclick={() => void store.lockAnyway()}
                    disabled={saving || store.working}
                    data-testid="lock-lose"
                >
                    Lock without saving
                </button>
                {#if canSave}
                    <button type="button" class="btn btn-ghost btn-sm" onclick={stay}>Cancel</button>
                    <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        onclick={() => void save()}
                        disabled={saving || store.working}
                        data-primary
                        data-testid="lock-save"
                    >
                        Save and lock
                    </button>
                {:else}
                    <button type="button" class="btn btn-primary btn-sm" onclick={stay} data-primary data-testid="lock-stay">Go back and save</button>
                {/if}
            {:else}
                <button type="button" class="btn btn-ghost btn-sm" onclick={stay} data-testid="lock-stay">Leave unlocked</button>
                <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onclick={() => void store.lockAnyway()}
                    aria-disabled={store.working}
                    data-primary
                    data-testid="lock-again"
                >
                    {#if store.working}<span class="loading loading-xs loading-spinner" aria-hidden="true"></span>{/if}
                    Try again
                </button>
            {/if}
        </div>
    </div>
    <button type="button" class="modal-backdrop" aria-label="Leave unlocked" onclick={stay} tabindex="-1">close</button>
</div>
