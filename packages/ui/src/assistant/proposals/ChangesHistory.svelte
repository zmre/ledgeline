<!-- The books' changes made through the assistant (plan 49 §7.4, A3): the
     last changesets, newest first, read from the engine (so they are there
     after a restart, unlike the chat), each with Undo. Undo restores the
     files only while they are unchanged since; otherwise the engine says
     which changed, and that is shown as it says it. -->
<script lang="ts">
    import {onMount} from "svelte";
    import type {AssistantProposals} from "./store.svelte";

    let {proposals}: {proposals: AssistantProposals} = $props();

    onMount(() => void proposals.loadHistory());

    const changesets = $derived(proposals.history?.changesets ?? []);

    function when(at: string): string {
        const date = new Date(at);
        return Number.isNaN(date.getTime()) ? at : date.toLocaleString();
    }
</script>

<section class="flex flex-col gap-3" aria-label="Changes made by the assistant" data-testid="changes-history">
    <p class="text-sm text-muted">
        Changes the assistant made to these books, newest first{proposals.history === null ? "" : `, the last ${proposals.history.keep} kept`}. Undo puts the
        files back as they were, but only while they are unchanged since the change.
    </p>

    {#if proposals.historyError !== null}
        <p class="text-sm text-error-text" role="alert">{proposals.historyError}</p>
    {/if}

    {#if proposals.history === null && proposals.historyLoading}
        <div class="flex justify-center py-4" aria-label="Loading the changes"><span class="loading loading-spinner"></span></div>
    {:else if proposals.history !== null && changesets.length === 0}
        <p class="text-sm text-muted">No changes yet.</p>
    {:else}
        <ul class="flex flex-col gap-2">
            {#each changesets as changeset (changeset.id)}
                {@const undone = changeset.undone || proposals.isUndone(changeset.id)}
                {@const refusal = proposals.undoErrors[changeset.id]}
                <li class="flex flex-col gap-1 rounded-box border border-base-content/10 p-2" data-testid="changeset">
                    <div class="flex flex-wrap items-center gap-2">
                        <span class="font-medium {undone ? 'text-muted line-through' : ''}">{changeset.title}</span>
                        <span class="text-xs text-muted">{when(changeset.appliedAt)}</span>
                        <span class="ml-auto">
                            {#if undone}
                                <span class="badge badge-ghost badge-sm">Undone</span>
                            {:else}
                                <button
                                    type="button"
                                    class="btn btn-xs"
                                    onclick={() => void proposals.undo(changeset.id)}
                                    disabled={proposals.undoing[changeset.id] === true}
                                    data-testid="changeset-undo"
                                >
                                    Undo
                                </button>
                            {/if}
                        </span>
                    </div>
                    <span class="font-mono text-xs break-all text-muted">{changeset.files.join(", ")}</span>
                    {#if refusal !== undefined}
                        <p class="text-sm whitespace-pre-wrap text-error-text" role="alert" data-testid="changeset-undo-error">{refusal}</p>
                    {/if}
                </li>
            {/each}
        </ul>
    {/if}
</section>
