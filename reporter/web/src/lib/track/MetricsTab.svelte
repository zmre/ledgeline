<!-- The Metrics tab (the Track area; `g m`): Today, or
     one tracker's detail when the URL names it
     (`?tab=metrics&tracker=&journal=&interval=`, so Back works). The root
     page shows it under its options bar, which carries section C's filter,
     sort, Undo and New tracker on Today. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {page} from "$app/state";
    import {app} from "#lib/app.svelte.js";
    import MetricsBar from "#lib/components/MetricsBar.svelte";
    import {goTab} from "#lib/nav.js";
    import MetricsOptions from "#lib/track/components/MetricsOptions.svelte";
    import TrackerDetail from "#lib/track/components/TrackerDetail.svelte";
    import TrackToday from "#lib/track/components/TrackToday.svelte";
    import {track} from "#lib/track/store.svelte.js";
    import type {Interval} from "#lib/track/types.js";

    const INTERVALS: readonly Interval[] = ["D", "W", "M", "Y"];

    const account = $derived(page.url.searchParams.get("tracker"));
    const journal = $derived(page.url.searchParams.get("journal") ?? track.list?.journals[0] ?? "");
    const interval = $derived.by((): Interval => {
        const asked = page.url.searchParams.get("interval") as Interval | null;
        return asked !== null && INTERVALS.includes(asked) ? asked : "W";
    });

    function show(params: Record<string, string> | null): void {
        goTab("metrics", params ?? {});
    }

    onMount(() => {
        // A report left open would keep the report scope's keys; Track has its own.
        untrack(() => void app.select(null));
    });
    // On mount, and again whenever another folder opens under it (the tab stays mounted).
    $effect(() => {
        const root = app.folder?.open === true ? app.folder.root : null;
        untrack(() => {
            track.useFolder(root);
            void track.load(true);
        });
    });
</script>

<svelte:head><title>Metrics — Ledgeline Reporter</title></svelte:head>

<MetricsBar tracker={account}>
    {#if account === null}<MetricsOptions openDetail={(j, a) => show({journal: j, tracker: a, interval})} />{/if}
</MetricsBar>

{#if app.folder !== null && !app.folder.open}
    <p class="p-6 text-base-content/70">Open a folder with your journals to track things.</p>
{:else if account !== null}
    {#key `${journal}|${account}`}
        <TrackerDetail {journal} {account} {interval} onInterval={(next) => show({journal, tracker: account, interval: next})} onBack={() => show(null)} />
    {/key}
{:else}
    <TrackToday openDetail={(j, a) => show({journal: j, tracker: a, interval})} />
{/if}
