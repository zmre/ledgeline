<!-- The Track area (`g t`, plan 57 §6): Today, or one tracker's detail when
     the URL names it (`?tracker=&journal=&interval=`, so Back works). -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import {app} from "#lib/app.svelte.js";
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
        const base = resolve("/track");
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
        void goto(params === null ? base : `${base}?${new URLSearchParams(params).toString()}`);
    }

    onMount(() => {
        // A report left open would keep the report scope's keys; Track has its own.
        untrack(() => void app.select(null));
        void track.load();
    });
</script>

<svelte:head><title>Track — Ledgeline Reporter</title></svelte:head>

{#if app.folder !== null && !app.folder.open}
    <p class="p-6 text-base-content/70">Open a folder with your journals to track things.</p>
{:else if account !== null}
    {#key `${journal}|${account}`}
        <TrackerDetail {journal} {account} {interval} onInterval={(next) => show({journal, tracker: account, interval: next})} onBack={() => show(null)} />
    {/key}
{:else}
    <TrackToday openDetail={(j, a) => show({journal: j, tracker: a, interval})} />
{/if}
