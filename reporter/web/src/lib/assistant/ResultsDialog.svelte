<!-- The assistant's results (plan 57 phase 8): Reporter has no full-page
     assistant view, so the panel's "results" link opens them here, over the
     report. Esc or Done closes it; the chat stays as it was. -->
<script lang="ts">
    import ResultsPane from "#ui/assistant/results/ResultsPane.svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {assistantChat} from "./app.svelte";
    import DatasetChart from "./DatasetChart.svelte";

    let {onClose}: {onClose: () => void} = $props();

    registerKeys({id: "assistant-results", priority: PRIORITY.overlay, modal: true, bindings: []});
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Assistant results"
    data-testid="assistant-results"
    use:dismissible={{onDismiss: onClose, trap: true}}
>
    <div class="modal-box flex h-[80vh] max-w-5xl flex-col">
        <div class="mb-2 flex items-center">
            <h3 class="mr-auto text-lg font-semibold">Assistant results</h3>
            <button type="button" class="btn btn-sm" data-control onclick={onClose}>Done</button>
        </div>
        <div class="min-h-0 grow">
            {#if assistantChat.results.views.length === 0}
                <p class="p-4 text-base-content/60">No results yet. Ask for a table or a chart.</p>
            {:else}
                <ResultsPane results={assistantChat.results} reports={assistantChat.reports} chart={DatasetChart} />
            {/if}
        </div>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={onClose}></button>
</div>
