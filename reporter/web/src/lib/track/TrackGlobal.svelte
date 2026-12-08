<!-- Track's part of the app shell, mounted once by the root layout: the
     global keys (`l`/`mod+l` quick log; `g m` and `g a` are the shell's) and the
     overlays any page can raise (quick log, New tracker, the commodity
     question). Kept out of +layout.svelte so the layout's edit is one line. -->
<script lang="ts">
    import {app} from "#lib/app.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import CommodityPrompt from "./components/CommodityPrompt.svelte";
    import NewTracker from "./components/NewTracker.svelte";
    import QuickLog from "./components/QuickLog.svelte";
    import {track} from "./store.svelte.js";

    const folderOpen = (): boolean => app.folder?.open === true;
    const noOverlay = (): boolean =>
        !app.chooserOpen && !app.settingsOpen && !app.paletteOpen && !track.quickOpen && !track.newOpen && track.commodity === null;

    provideActions({
        // MERGE SEAM (A): `go-track` / `go-accounts` moved to the layout as `go-metrics` / `go-accounts` (plan 58 U1, U2).
        "quick-log": {
            run: () => {
                // Quick log needs the trackers to complete names; load them if Today hasn't.
                if (track.list === null) void track.load();
                track.quickOpen = true;
            },
            enabled: () => folderOpen() && noOverlay(),
        },
    });
</script>

{#if track.quickOpen}<QuickLog />{/if}
{#if track.newOpen}<NewTracker />{/if}
{#if track.commodity !== null}<CommodityPrompt />{/if}
