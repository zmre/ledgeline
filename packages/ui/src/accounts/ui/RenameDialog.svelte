<!-- Rename an account (and everything under it) in every posting and in its
     declarations. A preview counts what changes, file by file; Rename then
     writes it all or nothing, refused if the journal moved since the
     preview. Mounted only while open, so its modal keymap layer lives exactly
     as long as the dialog. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY, type KeyGroup} from "#ui/keys/types.js";
    import type {AccountsApi} from "../api";
    import {validateName} from "../model";
    import type {RenamePreview} from "../types";
    import Kbd from "./Kbd.svelte";

    let {
        from,
        api,
        keyGroup,
        onClose,
        onRenamed,
        onConflict,
    }: {
        from: string;
        api: AccountsApi;
        keyGroup: KeyGroup;
        onClose: () => void;
        onRenamed: (to: string) => void;
        onConflict: () => void;
    } = $props();

    let to = $state("");
    let preview = $state<RenamePreview | null>(null);
    let busy = $state(false);
    let error = $state<string | null>(null);
    let input = $state<HTMLInputElement | null>(null);

    onMount(() => {
        to = from;
        input?.focus();
        input?.select();
    });

    /** A preview is only good for the name it was made for. */
    const stale = $derived(preview !== null && preview.to !== to.trim());

    async function runPreview(): Promise<void> {
        const name = to.trim();
        const problem = validateName(name) ?? (name === from ? "That is the name it already has." : null);
        if (problem !== null) {
            error = problem;
            return;
        }
        busy = true;
        error = null;
        const outcome = await api.rename({from, to: name, apply: false});
        busy = false;
        if (!outcome.ok) {
            error = outcome.failure.message;
            preview = null;
            return;
        }
        preview = outcome.value;
    }

    async function apply(): Promise<void> {
        if (preview === null || stale) return;
        busy = true;
        error = null;
        const outcome = await api.rename({from, to: preview.to, apply: true, base: preview.base});
        busy = false;
        if (!outcome.ok) {
            error = outcome.failure.conflict ? "The journal changed since the preview, so nothing was written. Preview again." : outcome.failure.message;
            if (outcome.failure.conflict) {
                preview = null;
                onConflict();
            }
            return;
        }
        onRenamed(outcome.value.to);
    }

    function submit(event: SubmitEvent): void {
        event.preventDefault();
        if (busy) return;
        if (preview !== null && !stale) void apply();
        else void runPreview();
    }

    registerKeys({
        id: "accounts-rename",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: "Escape", label: "Close the rename", group: untrack(() => keyGroup), run: () => onClose()}],
    });

    const plural = (n: number, one: string, many = `${one}s`): string => `${n.toLocaleString()} ${n === 1 ? one : many}`;
</script>

<div
    class="fixed inset-0 z-50 flex items-start justify-center bg-base-300/60 p-4 pt-[10vh]"
    role="presentation"
    use:dismissible={{onDismiss: () => onClose(), trap: true}}
>
    <div class="w-full max-w-lg" role="dialog" aria-modal="true" aria-label="Rename {from}">
        <form class="flex w-full flex-col gap-3 rounded-box bg-base-100 p-4 shadow-xl" onsubmit={submit} data-testid="accounts-rename">
            <h2 class="text-base font-semibold">Rename <code class="break-all">{from}</code></h2>
            <label class="flex flex-col gap-1 text-xs">
                <span class="font-medium">New name</span>
                <input
                    bind:this={input}
                    type="text"
                    class="input-bordered input w-full font-mono input-sm"
                    bind:value={to}
                    readonly={busy}
                    onkeydown={(event) => {
                        // Escape from inside the field closes too: the keymap skips text fields.
                        if (event.key === "Escape") {
                            event.preventDefault();
                            onClose();
                        }
                    }}
                    data-testid="accounts-rename-to"
                />
            </label>
            <p class="text-xs text-muted">Its subaccounts move with it. Postings and declarations are rewritten in every file, all at once or not at all.</p>

            {#if preview !== null && !stale}
                <div class="flex flex-col gap-1 rounded-box bg-base-200 p-2 text-sm" data-testid="accounts-rename-preview">
                    <p>
                        Renames {plural(preview.postings, "posting")} in {plural(preview.transactions, "transaction")} and {plural(
                            preview.declarations,
                            "declaration"
                        )}{#if preview.added > 0}, and declares {plural(preview.added, "new name")}{/if}, across {plural(preview.files.length, "file")}.
                    </p>
                    {#if preview.files.length > 0}
                        <ul class="list-inside list-disc text-xs">
                            {#each preview.files as file (file.journalId)}<li><code>{file.journalId}</code>: {plural(file.changes, "change")}</li>{/each}
                        </ul>
                    {/if}
                    {#if preview.merge}
                        <p class="text-xs text-warning-content" data-testid="accounts-rename-merge">
                            {preview.to} already exists, so the two accounts merge. This can't be split apart again.
                        </p>
                        {#if preview.carriedTags.length > 0}
                            <p class="text-xs" data-testid="accounts-rename-carried">
                                Moves onto {preview.to}'s declaration: {preview.carriedTags.join("; ")}.
                            </p>
                        {/if}
                        {#if preview.droppedComments.length > 0}
                            <div class="text-xs" data-testid="accounts-rename-dropped">
                                <p>These comments can't move, so they go with {from}'s declaration:</p>
                                <ul class="list-inside list-disc">
                                    {#each preview.droppedComments as comment, i (i)}<li><code class="break-all">{comment}</code></li>{/each}
                                </ul>
                            </div>
                        {/if}
                    {/if}
                    {#if preview.warnings.length > 0}
                        <ul class="list-inside list-disc text-xs text-warning-content" data-testid="accounts-rename-warnings">
                            {#each preview.warnings as warning, i (i)}<li>{warning}</li>{/each}
                        </ul>
                    {/if}
                    {#if preview.leftBehind > 0}
                        <p class="text-xs">
                            {plural(preview.leftBehind, "budget or rule line")} still name {from} and are left as written. Change them by hand.
                        </p>
                    {/if}
                    {#if preview.outsideFiles.length > 0}
                        <p class="text-xs">Writes through to {preview.outsideFiles.join(", ")}, outside your journal's folder.</p>
                    {/if}
                </div>
            {/if}
            {#if error !== null}<p class="text-sm text-error-text" role="alert" data-testid="accounts-rename-error">{error}</p>{/if}

            <div class="flex justify-end gap-2">
                <button type="button" class="btn btn-ghost btn-sm" onclick={onClose}>Cancel <Kbd keys="Escape" /></button>
                {#if preview !== null && !stale}
                    <button type="submit" class="btn btn-primary btn-sm" disabled={busy} data-testid="accounts-rename-apply">
                        {#if busy}<span class="loading loading-xs loading-spinner"></span>{/if}
                        Rename <Kbd keys="Enter" />
                    </button>
                {:else}
                    <button type="submit" class="btn btn-sm" disabled={busy} data-testid="accounts-rename-preview-button">
                        {#if busy}<span class="loading loading-xs loading-spinner"></span>{/if}
                        Preview <Kbd keys="Enter" />
                    </button>
                {/if}
            </div>
        </form>
    </div>
</div>
