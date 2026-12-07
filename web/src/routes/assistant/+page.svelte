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
    import {assistantChat, assistantStatus} from "#lib/assistant/app.svelte.js";
    import AssistantChat from "#ui/assistant/ui/AssistantChat.svelte";
    import ResultsPane from "#ui/assistant/results/ResultsPane.svelte";
    import SavedReportsList from "#ui/assistant/results/SavedReportsList.svelte";
    import DatasetChart from "#lib/assistant/DatasetChart.svelte";
    import {buildDatasetWorkbook, downloadWorkbook} from "#lib/export/xlsx.js";
    import type {WireDataset} from "#ui/assistant/types.js";

    /** A result as .xlsx, through the reports' own exporter. */
    async function exportWorkbook(dataset: WireDataset, file: string): Promise<void> {
        await downloadWorkbook(await buildDatasetWorkbook(dataset, {exported: new Date().toLocaleString()}), file);
    }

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

    // Below `lg` (a phone, a narrow window) the two columns don't fit side by
    // side: one shows at a time, switched by the tabs above them. A new table
    // or chart badges the Results tab rather than pulling the user away from
    // the answer they're reading.
    let pane = $state<"chat" | "side">("chat");
    let seenViews = $state(0);
    const unseen = $derived(Math.max(0, assistantChat.results.views.length - seenViews));
    $effect(() => {
        if (pane === "side") seenViews = assistantChat.results.views.length;
    });
    $effect(() => {
        if (!hasSide) pane = "chat";
    });
</script>

<svelte:head><title>Ledgeline — Assistant</title></svelte:head>

{#if assistantStatus.enabled}
    <div class="assistant-view flex flex-col gap-2" data-testid="assistant-view">
        {#if hasSide}
            <div role="tablist" class="tabs-box tabs shrink-0 self-center tabs-sm lg:hidden">
                <button
                    type="button"
                    role="tab"
                    class="tab {pane === 'chat' ? 'tab-active' : ''}"
                    aria-selected={pane === "chat"}
                    onclick={() => (pane = "chat")}
                >
                    Chat
                </button>
                <button
                    type="button"
                    role="tab"
                    class="tab gap-1 {pane === 'side' ? 'tab-active' : ''}"
                    aria-selected={pane === "side"}
                    onclick={() => (pane = "side")}
                    data-testid="assistant-results-tab"
                >
                    {hasResults ? "Results" : "Saved reports"}
                    {#if unseen > 0}<span class="badge badge-xs badge-primary">{unseen}</span>{/if}
                </button>
            </div>
        {/if}
        <div class="grid min-h-0 grow gap-4 {hasSide ? 'lg:grid-cols-[minmax(22rem,2fr)_3fr]' : ''}">
            <div
                class="mx-auto flex h-full min-h-0 w-full max-w-4xl flex-col rounded-box border border-base-content/10 {hasSide && pane !== 'chat'
                    ? 'max-lg:hidden'
                    : ''}"
            >
                <AssistantChat
                    chat={assistantChat}
                    profile={assistantStatus.profile}
                    profiles={assistantStatus.profiles}
                    onShowResult={() => (pane = "side")}
                />
            </div>
            {#if hasSide}
                <div class="flex min-h-0 flex-col gap-4 {pane !== 'side' ? 'max-lg:hidden' : ''}">
                    {#if hasReports}
                        <div class="max-h-64 shrink-0 overflow-auto rounded-box border border-base-content/10 p-3">
                            <SavedReportsList reports={assistantChat.reports} />
                        </div>
                    {/if}
                    {#if hasResults}
                        <div class="min-h-0 grow overflow-hidden rounded-box border border-base-content/10" data-testid="assistant-results">
                            <ResultsPane results={assistantChat.results} reports={assistantChat.reports} chart={DatasetChart} {exportWorkbook} />
                        </div>
                    {/if}
                </div>
            {/if}
        </div>
    </div>
{/if}

<style>
    /* The view fills the window under the header; <main>'s padding is 2rem. */
    .assistant-view {
        height: calc(100dvh - 7rem);
        min-height: 24rem;
    }

    /* In the iOS app the native bar and the home indicator take the room the
       HTML header would (app.css, plan 42). */
    :global(html.ll-native) .assistant-view {
        height: calc(100dvh - var(--ll-chrome-top) - 2rem - var(--ll-bottom-inset));
        min-height: 16rem;
    }
</style>
