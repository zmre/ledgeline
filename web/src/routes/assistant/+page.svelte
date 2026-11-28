<script lang="ts">
    // The assistant's full view (plan 49 A8, `g a`): the same conversation as
    // the side panel, full width, with the results pane (tables and charts,
    // WP5) on the right once there is something to put in it, under the saved
    // reports (§6.3) when there are any.
    //
    // Off means absent (A1): with the assistant off this route is not a page
    // at all, so a typed or remembered URL lands on the journal.
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {assistantChat} from "#lib/assistant/chatStore.svelte.js";
    import {assistantStatus} from "#lib/assistant/statusStore.svelte.js";
    import AssistantChat from "#lib/assistant/ui/AssistantChat.svelte";
    import ResultsPane from "#lib/assistant/results/ResultsPane.svelte";
    import SavedReportsList from "#lib/assistant/results/SavedReportsList.svelte";
    import {journal} from "#lib/stores/journal.svelte.js";

    $effect(() => {
        if (assistantStatus.status !== null && !assistantStatus.enabled) void goto(resolve("/"), {replace: true});
    });

    // Poll a running turn while this view is showing.
    $effect(() => (assistantStatus.enabled ? assistantChat.watch() : undefined));

    // The saved reports' list, from the engine, each time the view opens.
    $effect(() => {
        if (assistantStatus.enabled) void assistantChat.reports.refresh();
    });

    // The right-hand column, once there is something to show: results (WP5), saved reports (§6.3).
    const hasResults = $derived(assistantChat.results.views.length > 0);
    const hasReports = $derived(assistantChat.reports.recipes.length > 0);
    const hasSide = $derived(hasResults || hasReports);
</script>

<svelte:head><title>Ledgeline — Assistant</title></svelte:head>

{#if assistantStatus.enabled}
    <div class="grid h-[calc(100dvh-7rem)] min-h-96 gap-4 {hasSide ? 'lg:grid-cols-[minmax(22rem,2fr)_3fr]' : ''}" data-testid="assistant-view">
        <div class="mx-auto flex h-full min-h-0 w-full max-w-4xl flex-col rounded-box border border-base-content/10">
            <AssistantChat chat={assistantChat} profile={assistantStatus.profile} profiles={assistantStatus.profiles} />
        </div>
        {#if hasSide}
            <div class="flex min-h-0 flex-col gap-4">
                {#if hasReports}
                    <div class="max-h-64 shrink-0 overflow-auto rounded-box border border-base-content/10 p-3">
                        <SavedReportsList reports={assistantChat.reports} />
                    </div>
                {/if}
                {#if hasResults}
                    <div class="min-h-0 grow overflow-hidden rounded-box border border-base-content/10" data-testid="assistant-results">
                        <ResultsPane results={assistantChat.results} styles={journal.reportStyles} reports={assistantChat.reports} />
                    </div>
                {/if}
            </div>
        {/if}
    </div>
{/if}
