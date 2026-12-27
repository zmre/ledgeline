<!-- Choose the journals the report shown reads (the
     `choose-journals` action, from the "no journal" line, the problems
     drawer or the palette). The same checklist as New report; Enter or Save
     writes `journal:` relative to the report, Escape closes. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {initialTicks} from "#lib/editor/authoring.js";
    import {fetchJournals} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {JournalChoices} from "#lib/editor/types.js";
    import JournalChecklist from "./JournalChecklist.svelte";

    registerKeys({id: "choose-journals", priority: PRIORITY.overlay, modal: true, bindings: []});

    let choices = $state<JournalChoices | null>(null);
    let ticked = $state<string[]>([]);
    let error = $state<string | null>(null);
    let saving = $state(false);
    /** The folder's standalone journals, and any the report reads that another one includes: unlisted, a save would drop it. */
    const offered = $derived(choices === null ? [] : [...new Set([...choices.journals, ...choices.current])]);

    onMount(() => {
        fetchJournals(app.path)
            .then((c) => {
                choices = c;
                ticked = initialTicks(offered, c.current.length > 0 ? c.current : c.main);
            })
            .catch((e: unknown) => (error = e instanceof Error ? e.message : String(e)));
    });

    function save(): void {
        if (saving) return;
        saving = true;
        void editor.setJournals(ticked).finally(() => (saving = false));
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Journals"
    data-testid="journal-chooser"
    use:dismissible={{onDismiss: () => (editor.journalsOpen = false), trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-3 p-4">
        <h3 class="text-lg font-semibold">Journals for {app.detail?.title ?? app.path}</h3>
        {#if error !== null}<p class="text-error" role="alert">{error}</p>{/if}
        {#if choices === null}
            <p class="text-base-content/60">Loading…</p>
        {:else}
            {#if choices.entries.length > 0}
                <p class="text-xs text-base-content/60">Now: <code>journal: {choices.entries.join(", ")}</code></p>
            {/if}
            <JournalChecklist journals={offered} main={choices.main} bind:ticked autofocus onsubmit={save} />
            <p class="text-xs text-base-content/60">Written relative to the report, so it works whichever folder Reporter opens.</p>
        {/if}
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={() => (editor.journalsOpen = false)}>Cancel</button>
            <button type="button" class="btn btn-primary btn-sm" data-control data-testid="journals-save" disabled={choices === null || saving} onclick={save}>
                Save
            </button>
        </div>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (editor.journalsOpen = false)}></button>
</div>
