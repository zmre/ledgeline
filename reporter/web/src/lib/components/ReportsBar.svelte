<!-- The Reports tab's options bar (plan 58 U3, U5), in three parts:
     - left, finding and making reports: Browse (an icon), New report, then
       the breadcrumb, drawn here from the report's root-relative path (a
       folder crumb opens Browse on that folder; nothing navigates inside MBR);
     - middle, the view: Dashboard, Document, Slides;
     - right, the open report: Blocks (Add block, Layout, Edit each block,
       Edit markdown), Manage file (rename or move) and Export.
     Every button is a registered action but the per-block items, which open
     the block editor on their block; an action whose id isn't registered
     (yet) is left out. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {keyHintsShown} from "#ui/keys/hint.svelte.js";
    import ActionButton from "./ActionButton.svelte";
    import Icon from "./Icon.svelte";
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
    const renameAction = firstAction(["rename-report", "move-report", "report.rename"]);

    const viewActions: Record<string, ActionId> = {document: "view-document", dashboard: "view-dashboard", slides: "view-slides"};

    const blocks = $derived(app.detail?.blocks ?? []);

    function editBlock(id: string): void {
        app.blocksMenuOpen = false;
        app.focusedBlock = id;
        app.editHook?.(id);
    }

    const menu = "absolute right-0 z-20 mt-1 flex flex-col gap-0.5 rounded-box border border-base-300 bg-base-100 p-1 shadow";
    const item = "btn justify-start btn-ghost font-normal btn-xs";
</script>

<div
    class="flex min-h-11 shrink-0 flex-wrap items-center gap-2 border-b border-base-300 px-3 py-1.5"
    class:hidden={shell.chromeHidden}
    role="toolbar"
    aria-label="Report"
    data-testid="reports-bar"
>
    <div class="flex min-w-0 flex-1 items-center gap-1">
        <ActionButton action="browse" class="btn btn-square btn-ghost btn-xs">
            <Icon name="sidebar" />
            <span class="sr-only">Browse</span>
        </ActionButton>
        <!-- MERGE SEAM (editor) -->
        <ActionButton action="new-report" class="btn gap-1 btn-ghost btn-xs">
            <Icon name="plus" class="size-3.5" />
            New report
        </ActionButton>
        <span class="mx-1 h-4 w-px bg-base-300" aria-hidden="true"></span>
        <nav class="flex min-w-0 items-center gap-1 text-sm" aria-label="Breadcrumb" data-testid="breadcrumb">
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
    </div>

    {#if app.path !== null}
        <div class="flex items-center gap-1.5">
            <div class="join" role="group" aria-label="View">
                {#each VIEWS as view (view)}
                    <ActionButton
                        action={viewActions[view]}
                        class="btn join-item btn-xs {app.view === view ? 'btn-primary' : ''}"
                        pressed={app.view === view}
                        hintKeys="v"
                        hintNote="cycles the views"
                    >
                        {VIEW_LABELS[view]}
                    </ActionButton>
                {/each}
            </div>
            {#if keyHintsShown()}<kbd class="kbd kbd-xs opacity-60" title="v cycles the views" data-testid="view-key-hint">v</kbd>{/if}
        </div>

        <div class="flex flex-1 flex-wrap items-center justify-end gap-1">
            <div class="relative" use:dismissible={{onDismiss: () => (app.blocksMenuOpen = false), outside: true, active: app.blocksMenuOpen}}>
                <ActionButton action="blocks-menu" class="btn gap-1 btn-ghost btn-xs" pressed={app.blocksMenuOpen}>
                    <Icon name="blocks" class="size-3.5" />
                    Blocks
                    <Icon name="chevron-down" class="size-3" />
                </ActionButton>
                {#if app.blocksMenuOpen}
                    <!-- A pick closes the menu (each item is a button, which has the keys). -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div
                        class="{menu} max-h-[70vh] w-64 overflow-y-auto"
                        role="menu"
                        tabindex="-1"
                        data-testid="blocks-menu"
                        onclick={() => (app.blocksMenuOpen = false)}
                    >
                        <!-- MERGE SEAM (E): the dashboard layout editor (plan 58 E). -->
                        <ActionButton action="new-block" class={item} showKeys>Add block</ActionButton>
                        <ActionButton action="report.layout" class={item}>Layout</ActionButton>
                        {#if blocks.length > 0}
                            <hr class="my-1 border-base-300" />
                            {#each blocks as block (block.id)}
                                <button
                                    type="button"
                                    data-control
                                    role="menuitem"
                                    class="{item} min-w-0"
                                    title="Edit {block.title ?? block.id}"
                                    data-testid="blocks-menu-edit"
                                    onclick={() => editBlock(block.id)}
                                >
                                    <span class="truncate">Edit {block.title ?? `block ${block.ordinal + 1}`}</span>
                                </button>
                            {/each}
                        {/if}
                        <hr class="my-1 border-base-300" />
                        <ActionButton action="edit-source" class={item} showKeys>Edit markdown</ActionButton>
                    </div>
                {/if}
            </div>
            {#if renameAction !== null}
                <ActionButton action={renameAction} class="btn gap-1 btn-ghost btn-xs">
                    <Icon name="folder" class="size-3.5" />
                    Manage file
                </ActionButton>
            {/if}
            <div class="relative" use:dismissible={{onDismiss: () => (app.exportMenuOpen = false), outside: true, active: app.exportMenuOpen}}>
                <ActionButton action="export-menu" class="btn gap-1 btn-xs" pressed={app.exportMenuOpen}>
                    <Icon name="share" class="size-3.5" />
                    Export
                    <Icon name="chevron-down" class="size-3" />
                </ActionButton>
                {#if app.exportMenuOpen}
                    <div class="{menu} w-40" role="menu" data-testid="export-menu">
                        {#if app.capabilities.pdf}
                            <ActionButton action="export-pdf" class={item}>PDF</ActionButton>
                        {/if}
                        <ActionButton action="export-xlsx" class={item}>Excel</ActionButton>
                    </div>
                {/if}
            </div>
        </div>
    {/if}
</div>
