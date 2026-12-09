<!-- Track's part of the app shell, mounted once by the root layout: the
     global keys (`q`/`mod+l` quick log, `Q` full entry; `g m` and `g a` are the shell's,
     `⌘⌥1`–`⌘⌥0` a favourite), the round + button that opens the quick
     logger on every tab (plan 58 U9), the overlays any page can raise
     (quick log, New tracker, the commodity question). Kept out of +layout.svelte so
     the layout's edit is one line. -->
<script lang="ts">
    import {shell} from "#lib/shell.svelte.js";
    import {app} from "#lib/app.svelte.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import CommodityPrompt from "./components/CommodityPrompt.svelte";
    import NewTracker from "./components/NewTracker.svelte";
    import QuickLog from "./components/QuickLog.svelte";
    import {slotOfKeys} from "./quicklog.js";
    import {track} from "./store.svelte.js";

    const folderOpen = (): boolean => app.folder?.open === true;
    const noOverlay = (): boolean => !app.chooserOpen && !app.settingsOpen && !track.quickOpen && !track.newOpen && track.commodity === null;

    provideActions({
        "quick-log": {run: () => track.openQuick(), enabled: () => folderOpen() && noOverlay()},
        "quick-log-slot": {run: (keys) => track.openQuick(slotOfKeys(keys)), enabled: () => folderOpen() && noOverlay()},
        "full-entry": {run: () => track.openQuick(null, true), enabled: () => folderOpen() && noOverlay()},
    });
</script>

{#if folderOpen()}
    <ActionButton
        action="quick-log"
        class="btn fixed right-6 bottom-6 z-20 btn-circle text-2xl shadow-lg btn-lg btn-primary print:hidden {shell.chromeHidden ? 'hidden' : ''}"
    >
        <span aria-hidden="true">+</span><span class="sr-only">Quick log</span>
    </ActionButton>
{/if}
{#if track.quickOpen}<QuickLog />{/if}
{#if track.newOpen}<NewTracker />{/if}
{#if track.commodity !== null}<CommodityPrompt />{/if}
