<!-- Reporter's assistant (plan 57 phase 8), mounted once by the root layout:
     connects the status store, provides the `assistant` action (mod+j
     toggles the panel), and
     shows the shared side panel and the results dialog. While the server says
     the assistant is off (A1), nothing shows and the key does nothing; the
     profiles are in Settings. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import AssistantPanel from "#ui/assistant/ui/AssistantPanel.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {assistantChat, assistantStatus} from "./app.svelte";
    import ResultsDialog from "./ResultsDialog.svelte";

    /** Where the panel starts: under the top bar, as in Ledgeline. */
    let {top = 0}: {top?: number} = $props();

    let resultsOpen = $state(false);

    onMount(() => void assistantStatus.connect(""));

    provideActions({
        assistant: {
            run: () => assistantChat.togglePanel(),
            enabled: () => assistantStatus.enabled,
        },
    });

    // Turned off in Settings (or the folder's file): the chat goes too.
    $effect(() => {
        if (assistantStatus.status !== null && !assistantStatus.enabled) untrack(() => assistantChat.shutDown());
    });

    const shown = $derived(assistantStatus.enabled && assistantChat.panelOpen);
</script>

{#if shown}
    <AssistantPanel
        {top}
        chat={assistantChat}
        profile={assistantStatus.profile}
        profiles={assistantStatus.profiles}
        onOpenFullView={() => (resultsOpen = true)}
    />
{/if}
{#if resultsOpen && assistantStatus.enabled}
    <ResultsDialog
        onClose={() => {
            resultsOpen = false;
            // The shared panel closes itself to show results (Ledgeline goes to
            // its full view); here they are a dialog, so the chat comes back.
            assistantChat.openPanel();
        }}
    />
{/if}
