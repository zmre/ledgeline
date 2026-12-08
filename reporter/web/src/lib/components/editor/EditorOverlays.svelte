<!-- The block editor's actions and overlays (plan 57 §7, §7.1), mounted once
     by the layout: Edit (`e`), New block (`n`), Move (`alt+↑/↓`), Delete
     (`mod+Backspace`), the source view (`E`), Refresh snapshots (`R`),
     Duplicate, New report (`mod+n`). The widget's Edit button arrives as
     `app.editHook`. -->
<script lang="ts">
    import {app} from "#lib/app.svelte.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import AddBlockDialog from "./AddBlockDialog.svelte";
    import BlockEditor from "./BlockEditor.svelte";
    import ConfirmDelete from "./ConfirmDelete.svelte";
    import NewReportDialog from "./NewReportDialog.svelte";
    import SourceView from "./SourceView.svelte";

    $effect(() => {
        app.editHook = (id) => void (id === null ? editor.openSource() : editor.openBlock(id));
        return () => {
            app.editHook = null;
        };
    });

    // Plan 58 D2: the last input decides whether a block focused after a
    // write shows its ring (keys typed in the frame arrive as messages).
    $effect(() => {
        const keys = (event: KeyboardEvent): void => {
            if (!["Shift", "Control", "Alt", "Meta"].includes(event.key)) app.navigatingByKeys = true;
        };
        const pointer = (): void => {
            app.navigatingByKeys = false;
        };
        window.addEventListener("keydown", keys, {capture: true});
        window.addEventListener("pointerdown", pointer, {capture: true});
        return () => {
            window.removeEventListener("keydown", keys, {capture: true});
            window.removeEventListener("pointerdown", pointer, {capture: true});
        };
    });

    const free = () => !editor.open && !app.chooserOpen && !app.paletteOpen && !app.settingsOpen && app.expand === null;
    const shown = () => free() && app.detail !== null;
    const focused = () => shown() && app.focusedBlock !== null;

    provideActions({
        "new-report": {run: () => (editor.newOpen = true), enabled: () => free() && app.folder?.open === true},
        "edit-block": {run: () => app.editHook?.(app.focusedBlock), enabled: shown},
        "new-block": {run: () => (editor.addOpen = true), enabled: shown},
        "move-block-up": {run: () => editor.move("up"), enabled: focused},
        "move-block-down": {run: () => editor.move("down"), enabled: focused},
        "delete-block": {run: () => editor.askDelete(), enabled: focused},
        "edit-source": {run: () => void editor.openSource(), enabled: shown},
        "refresh-snapshots": {run: () => void editor.refreshSnapshots(), enabled: shown},
        "duplicate-report": {run: () => void editor.duplicate(), enabled: shown},
    });
</script>

{#if editor.draft !== null}<BlockEditor draft={editor.draft} />{/if}
{#if editor.sourceView !== null}<SourceView view={editor.sourceView} />{/if}
{#if editor.addOpen}<AddBlockDialog />{/if}
{#if editor.newOpen}<NewReportDialog />{/if}
{#if editor.confirmDelete !== null}<ConfirmDelete />{/if}
{#if editor.loading !== null}<div class="toast toast-start" role="status"><div class="alert">{editor.loading}</div></div>{/if}
