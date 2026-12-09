<!-- Saved reports (plan 49 §6.3): the recipes kept by the engine, the open
     books' first. Run replays one on today's books without the model and
     opens it as a results tab; Rename and Delete edit the engine's file. A
     run that can't go ahead (the books lack its accounts, a hand edit the
     engine refuses) says why under that report. Every action is a button
     or a field, so the list is reachable from the keyboard; Rename takes
     Enter to keep and Escape to cancel. -->
<script lang="ts">
    import {tick} from "svelte";
    import type {SavedReports} from "./savedReports.svelte";

    let {reports}: {reports: SavedReports} = $props();

    /** The report being renamed, and the name typed so far. */
    let renaming = $state<{id: string; name: string} | null>(null);
    /** The report whose Delete was pressed once (a second press deletes). */
    let confirming = $state<string | null>(null);
    let actionError = $state<{id: string; message: string} | null>(null);
    let renameInput = $state<HTMLInputElement | null>(null);

    const KIND_LABELS: Record<string, string> = {
        table: "Table",
        bar: "Bar chart",
        stacked_bar: "Stacked bars",
        line: "Line chart",
        area: "Area chart",
        pie: "Pie",
        waterfall: "Waterfall",
    };

    async function startRename(id: string, name: string): Promise<void> {
        renaming = {id, name};
        confirming = null;
        await tick();
        renameInput?.focus();
        renameInput?.select();
    }

    async function act(id: string, work: () => Promise<void>): Promise<void> {
        actionError = null;
        try {
            await work();
        } catch (error) {
            actionError = {id, message: error instanceof Error ? error.message : String(error)};
        }
    }

    async function rename(): Promise<void> {
        if (renaming === null) return;
        const {id, name} = renaming;
        await act(id, async () => {
            await reports.rename(id, name);
            renaming = null;
        });
    }

    async function remove(id: string): Promise<void> {
        if (confirming !== id) {
            confirming = id;
            return;
        }
        confirming = null;
        await act(id, () => reports.remove(id));
    }
</script>

<section class="flex min-h-0 flex-col gap-2" aria-label="Saved reports" data-testid="saved-reports">
    <h2 class="text-sm font-semibold">Saved reports</h2>
    {#if reports.error !== null}
        <p class="text-sm text-error-text" role="alert">{reports.error}</p>
    {:else if reports.loaded && reports.recipes.length === 0}
        <p class="text-xs text-muted" data-testid="saved-reports-empty">
            None yet. Save as report on a result keeps how it was made, so it can be run again on later books without the assistant.
        </p>
    {/if}
    {#if reports.recipes.length > 0}
        <ul class="flex flex-col gap-1">
            {#each reports.recipes as recipe, index (recipe.id ?? `unreadable-${index}`)}
                {@const id = recipe.id}
                <li class="flex flex-col gap-1 rounded-box border border-base-content/10 px-2 py-1.5" data-testid="saved-report">
                    {#if id !== null && renaming?.id === id}
                        <form
                            class="flex items-center gap-2"
                            onsubmit={(event) => {
                                event.preventDefault();
                                void rename();
                            }}
                        >
                            <input
                                class="input grow input-sm"
                                aria-label="New name for {recipe.name}"
                                maxlength="120"
                                bind:this={renameInput}
                                bind:value={renaming.name}
                                onkeydown={(event) => {
                                    if (event.key === "Escape") {
                                        event.stopPropagation();
                                        renaming = null;
                                    }
                                }}
                                data-testid="saved-report-name-input"
                            />
                            <button type="submit" class="btn btn-primary btn-xs">Rename</button>
                            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (renaming = null)}>Cancel</button>
                        </form>
                    {:else}
                        <div class="flex flex-wrap items-center gap-2">
                            <span class="font-medium" data-testid="saved-report-name">{recipe.name}</span>
                            <span class="text-xs text-muted">{recipe.view === null ? "" : (KIND_LABELS[recipe.view.kind] ?? recipe.view.kind)}</span>
                            {#if !recipe.thisLedger && recipe.ledger !== ""}
                                <span class="badge badge-ghost badge-sm" title={recipe.ledger}>Other books</span>
                            {/if}
                            {#if id !== null}
                                <span class="ml-auto flex gap-1">
                                    <button
                                        type="button"
                                        class="btn btn-xs"
                                        disabled={recipe.problem !== null || reports.running !== null}
                                        aria-label="Run {recipe.name}"
                                        onclick={() => void reports.run(id)}
                                        data-testid="saved-report-run"
                                    >
                                        {#if reports.running === id}<span class="loading loading-xs loading-spinner"></span>{/if}
                                        Run
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs"
                                        aria-label="Rename {recipe.name}"
                                        onclick={() => void startRename(id, recipe.name)}
                                        data-testid="saved-report-rename"
                                    >
                                        Rename
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs {confirming === id ? 'text-error-text' : ''}"
                                        aria-label={confirming === id ? `Really delete ${recipe.name}` : `Delete ${recipe.name}`}
                                        onclick={() => void remove(id)}
                                        onblur={() => {
                                            if (confirming === id) confirming = null;
                                        }}
                                        data-testid="saved-report-delete"
                                    >
                                        {confirming === id ? "Delete?" : "Delete"}
                                    </button>
                                </span>
                            {/if}
                        </div>
                    {/if}
                    {#if recipe.steps.length > 0}
                        <span class="text-xs break-words text-muted">{recipe.steps.join(" → ")}</span>
                    {/if}
                    {#if recipe.problem !== null}
                        <p class="text-xs text-error-text" data-testid="saved-report-problem">Can't be run: {recipe.problem}</p>
                    {/if}
                    {#if id !== null && reports.runError?.id === id}
                        <p class="text-sm text-error-text" role="alert" data-testid="saved-report-error">{reports.runError.message}</p>
                    {/if}
                    {#if id !== null && actionError?.id === id}
                        <p class="text-sm text-error-text" role="alert">{actionError.message}</p>
                    {/if}
                </li>
            {/each}
        </ul>
    {/if}
</section>
