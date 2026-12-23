<!-- Track's part of the app shell, mounted once by the root layout: the
     global keys (`q`/`mod+l` quick log, `Q` full entry; `g m` and `g a` are the shell's,
     `⌘⌥1`–`⌘⌥0` a favourite), the round + button that opens the quick
     logger on every tab, the overlays any page can raise
     (quick log, New tracker, the commodity question). Kept out of +layout.svelte so
     the layout's edit is one line. -->
<script lang="ts">
    import {page} from "$app/state";
    import {isNative} from "#ui/native/detect.js";
    import {FULL_ENTRY_EVENT, fullEntrySlot, openLogSheet} from "#lib/native/app.js";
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

    /** The quick logger; in the iOS app, the app's own log sheet. */
    const quick = (slot: number | null): void => {
        if (!openLogSheet(slot)) track.openQuick(slot);
    };
    $effect(() => {
        if (!isNative()) return;
        const onFull = (event: Event): void => {
            const slot = fullEntrySlot((event as CustomEvent<unknown>).detail);
            track.openQuick(slot, slot === null);
        };
        window.addEventListener(FULL_ENTRY_EVENT, onFull);
        return () => window.removeEventListener(FULL_ENTRY_EVENT, onFull);
    });

    provideActions({
        "quick-log": {run: () => quick(null), enabled: () => folderOpen() && noOverlay()},
        "quick-log-slot": {run: (keys) => quick(slotOfKeys(keys)), enabled: () => folderOpen() && noOverlay()},
        "full-entry": {run: () => track.openQuick(null, true), enabled: () => folderOpen() && noOverlay()},
    });
</script>

{#if folderOpen() && !(isNative() && page.route.id === "/settings")}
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
