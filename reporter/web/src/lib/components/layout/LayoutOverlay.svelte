<!-- The layout editor's host (plan 58 E), mounted once by the layout: the
     "Layout…" action (`report.layout`, on the Reports bar and in the
     palette), the editor while it is open, and opening it on a dashboard
     the new-report dialog just created. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {app} from "#lib/app.svelte.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {layoutEditor} from "#lib/layout/store.svelte.js";
    import LayoutEditor from "./LayoutEditor.svelte";

    const free = () =>
        app.detail !== null && !layoutEditor.open && !editor.open && !app.chooserOpen && !app.paletteOpen && !app.settingsOpen && app.expand === null;

    provideActions({
        "report.layout": {run: () => void layoutEditor.openEditor(), enabled: free},
    });

    // A dashboard preset just created: its editor opens once it has loaded.
    $effect(() => {
        const path = app.detail?.path;
        if (path !== undefined) untrack(() => layoutEditor.onLoaded(path));
    });
</script>

{#if layoutEditor.draft !== null}
    <LayoutEditor draft={layoutEditor.draft} />
{/if}
