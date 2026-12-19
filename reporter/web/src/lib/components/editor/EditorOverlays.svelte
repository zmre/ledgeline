<!-- The block editor's actions and overlays, mounted once
     by the layout: Edit (`e`), New block (`n`), Move (`alt+↑/↓`), Delete
     (`mod+Backspace`), the source view (`E`), Refresh snapshots (`R`),
     Duplicate, New report (`mod+n`), Rename/move and the journal chooser,
     and the report's problems for the drawer. The widget's Edit
     button arrives as `app.editHook`. The source view, and the widget's Edit
     with no block, open the external editor instead when it is on. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {app} from "#lib/app.svelte.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import {editMarkdown} from "#lib/externalEditor.svelte.js";
    import {reportProblems} from "#lib/editor/reportProblems.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {problems} from "#lib/problems.svelte.js";
    import AddBlockDialog from "./AddBlockDialog.svelte";
    import BlockEditor from "./BlockEditor.svelte";
    import ConfirmDelete from "./ConfirmDelete.svelte";
    import JournalChooser from "./JournalChooser.svelte";
    import NewReportDialog from "./NewReportDialog.svelte";
    import RenameDialog from "./RenameDialog.svelte";
    import SourceView from "./SourceView.svelte";
    import UnusedArgs from "./UnusedArgs.svelte";

    $effect(() => {
        // No block: the same "edit the markdown" as `E`.
        app.editHook = (id) => void (id === null ? editMarkdown(null, () => editor.openSource()) : editor.openBlock(id));
        app.moveHook = (direction) => editor.move(direction);
        return () => {
            app.editHook = null;
            app.moveHook = null;
        };
    });

    // The last input decides whether a block focused after a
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

    // Not the palette: it lists these (and runs them after it closes); its
    // modal layer already keeps their keys while it is open.
    const free = () => !editor.open && !app.chooserOpen && !app.settingsOpen && app.expand === null;
    const shown = () => free() && app.detail !== null;
    const focused = () => shown() && app.focusedBlock !== null;

    provideActions({
        "new-report": {run: () => (editor.newOpen = true), enabled: () => free() && app.folder?.open === true},
        "edit-block": {run: () => app.editHook?.(app.focusedBlock), enabled: shown},
        "new-block": {run: () => (editor.addOpen = true), enabled: shown},
        "move-block-up": {run: () => editor.move("up"), enabled: focused},
        "move-block-down": {run: () => editor.move("down"), enabled: focused},
        "delete-block": {run: () => editor.askDelete(), enabled: focused},
        "edit-source": {run: () => void editMarkdown(app.focusedBlock, () => editor.openSource()), enabled: shown},
        "refresh-snapshots": {run: () => void editor.refreshSnapshots(), enabled: shown},
        "duplicate-report": {run: () => void editor.duplicate(), enabled: shown},
        // The shell's Reports bar and its "no journal" line run these by id.
        "report.rename": {run: () => (editor.renameOpen = true), enabled: shown},
        "choose-journals": {run: () => (editor.journalsOpen = true), enabled: shown},
    });

    // The open report's problems go to the problems drawer
    // (the shell draws it), each with its fix.
    $effect(() => {
        const detail = app.detail;
        untrack(() =>
            problems.set(
                "reports",
                detail === null
                    ? []
                    : reportProblems(detail, {
                          chooseJournals: () => (editor.journalsOpen = true),
                          makeRelative: () => void editor.makeRelative(),
                      })
            )
        );
    });
</script>

{#if editor.draft !== null}<BlockEditor draft={editor.draft} />{/if}
{#if editor.sourceView !== null}<SourceView view={editor.sourceView} />{/if}
{#if editor.addOpen}<AddBlockDialog />{/if}
{#if editor.newOpen}<NewReportDialog />{/if}
{#if editor.renameOpen}<RenameDialog />{/if}
{#if editor.journalsOpen}<JournalChooser />{/if}
{#if editor.confirmDelete !== null}<ConfirmDelete />{/if}
<UnusedArgs />
{#if editor.loading !== null}<div class="toast toast-start" role="status"><div class="alert">{editor.loading}</div></div>{/if}
