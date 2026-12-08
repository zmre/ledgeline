<!-- Track's part of the app shell, mounted once by the root layout: the
     global keys (`g t` Track, `g a` accounts, `q`/`mod+l` quick log,
     `⌘⌥1`–`⌘⌥0` a favourite), the round + button that opens the quick
     logger on every tab (plan 58 U9), the overlays any page can raise
     (quick log, New tracker, the commodity question). Kept out of +layout.svelte so
     the layout's edit is one line. -->
<script lang="ts">
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {app} from "#lib/app.svelte.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import CommodityPrompt from "./components/CommodityPrompt.svelte";
    import NewTracker from "./components/NewTracker.svelte";
    import QuickLog from "./components/QuickLog.svelte";
    import {slotOfKeys} from "./quicklog.js";
    import {track} from "./store.svelte.js";

    const folderOpen = (): boolean => app.folder?.open === true;
    const noOverlay = (): boolean =>
        !app.chooserOpen && !app.settingsOpen && !app.paletteOpen && !track.quickOpen && !track.newOpen && track.commodity === null;

    provideActions({
        "go-track": {run: () => void goto(resolve("/track")), enabled: folderOpen},
        "go-accounts": {run: () => void goto(resolve("/accounts")), enabled: folderOpen},
        "quick-log": {run: () => track.openQuick(), enabled: () => folderOpen() && noOverlay()},
        "quick-log-slot": {run: (keys) => track.openQuick(slotOfKeys(keys)), enabled: () => folderOpen() && noOverlay()},
    });
</script>

{#if folderOpen()}
    <ActionButton action="quick-log" class="btn fixed right-6 bottom-6 z-20 btn-circle text-2xl shadow-lg btn-lg btn-primary print:hidden">
        <span aria-hidden="true">+</span><span class="sr-only">Quick log</span>
    </ActionButton>
{/if}
{#if track.quickOpen}<QuickLog />{/if}
{#if track.newOpen}<NewTracker />{/if}
{#if track.commodity !== null}<CommodityPrompt />{/if}
