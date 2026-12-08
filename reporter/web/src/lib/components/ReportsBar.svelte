<!-- The Reports tab's options bar (plan 58 U3, U5): the breadcrumb, drawn
     here from the report's root-relative path (a folder crumb opens Browse on
     that folder; nothing navigates inside MBR), then Browse, New report, Add
     block, Edit markdown, Rename/move, the view and Export. Every button is a
     registered action; one whose id isn't registered (yet) is left out. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import ActionButton from "./ActionButton.svelte";
    import {app} from "#lib/app.svelte.js";
    import {isActionId, type ActionId} from "#lib/keys/actions.js";
    import {breadcrumb} from "#lib/shell.js";
    import {shell} from "#lib/shell.svelte.js";
    import {VIEWS} from "#lib/types.js";
    import {VIEW_LABELS} from "#lib/views.js";

    const title = $derived(app.detail?.title ?? app.current?.title ?? app.path ?? "");
    const crumbs = $derived(app.path === null ? null : breadcrumb(app.path, title));

    /** The first of `ids` that is a registered action. */
    const firstAction = (ids: readonly string[]): ActionId | null => (ids.find((id) => isActionId(id)) as ActionId | undefined) ?? null;
    // MERGE SEAM (A): section B registers the rename/move action; whichever of
    // these ids it uses shows here, and nothing does until then.
    const renameAction = firstAction(["rename-report", "move-report", "report.rename"]);

    const viewActions: Record<string, ActionId> = {document: "view-document", dashboard: "view-dashboard", slides: "view-slides"};
</script>

<div
    class="flex min-h-11 shrink-0 flex-wrap items-center gap-2 border-b border-base-300 px-3 py-1.5"
    role="toolbar"
    aria-label="Report"
    data-testid="reports-bar"
>
    <nav class="mr-auto flex min-w-0 items-center gap-1 text-sm" aria-label="Breadcrumb" data-testid="breadcrumb">
        {#if crumbs === null}
            <h2 class="truncate font-semibold">Reports</h2>
        {:else}
            {#each crumbs.folders as crumb (crumb.folder + crumb.label)}
                <button
                    type="button"
                    data-control
                    class="btn max-w-40 min-w-0 shrink btn-ghost px-1 font-normal text-base-content/70 btn-xs"
                    title="Browse {crumb.folder}"
                    data-folder={crumb.folder}
                    onclick={() => shell.openBrowse(crumb.folder)}
                >
                    <span class="truncate">{crumb.label}</span>
                </button>
                <span class="text-base-content/40" aria-hidden="true">/</span>
            {/each}
            <h2 class="min-w-0 truncate font-semibold" title={app.path ?? undefined} data-testid="report-title">{crumbs.title}</h2>
        {/if}
    </nav>
    <div class="flex flex-wrap items-center gap-1">
        <ActionButton action="browse" class="btn btn-ghost btn-xs">Browse</ActionButton>
        <!-- MERGE SEAM (editor) -->
        <ActionButton action="new-report" class="btn btn-ghost btn-xs">New report</ActionButton>
        {#if app.path !== null}
            <ActionButton action="new-block" class="btn btn-ghost btn-xs">Add block</ActionButton>
            <ActionButton action="edit-source" class="btn btn-ghost btn-xs">Edit markdown</ActionButton>
            {#if renameAction !== null}
                <ActionButton action={renameAction} class="btn btn-ghost btn-xs">Rename/move</ActionButton>
            {/if}
            <div class="join" role="group" aria-label="View">
                {#each VIEWS as view (view)}
                    <ActionButton action={viewActions[view]} class="btn join-item btn-xs {app.view === view ? 'btn-primary' : ''}" pressed={app.view === view}>
                        {VIEW_LABELS[view]}
                    </ActionButton>
                {/each}
            </div>
            <!-- MERGE SEAM (E): the dashboard layout editor (plan 58 E). -->
            <ActionButton action="report.layout" class="btn btn-ghost btn-xs">Layout…</ActionButton>
            <div class="relative" use:dismissible={{onDismiss: () => (app.exportMenuOpen = false), outside: true, active: app.exportMenuOpen}}>
                <ActionButton action="export-menu" class="btn btn-xs" pressed={app.exportMenuOpen}>Export</ActionButton>
                {#if app.exportMenuOpen}
                    <div
                        class="absolute right-0 z-20 mt-1 flex w-40 flex-col gap-1 rounded-box border border-base-300 bg-base-100 p-1 shadow"
                        role="menu"
                        data-testid="export-menu"
                    >
                        {#if app.capabilities.pdf}
                            <ActionButton action="export-pdf" class="btn justify-start btn-ghost btn-xs">PDF…</ActionButton>
                        {/if}
                        <ActionButton action="export-xlsx" class="btn justify-start btn-ghost btn-xs">Excel</ActionButton>
                    </div>
                {/if}
            </div>
        {/if}
    </div>
</div>
