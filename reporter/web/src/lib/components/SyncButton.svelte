<!-- Sync in the top bar: a compact status ("Synced 2 h ago", "Syncing…",
     "Syncing on another device") and the Sync now button (`mod+S`), shown
     only when the open folder's books have sync set up in Ledgeline. The
     action is provided here, so the key works with the bars hidden; the
     status is read on a timer, faster while a run is going. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {app} from "#lib/app.svelte.js";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {attention, statusText} from "#lib/sync/model.js";
    import {syncStore} from "#lib/sync/store.svelte.js";
    import ActionButton from "./ActionButton.svelte";

    provideActions({
        "sync-now": {
            run: () => void syncStore.syncNow((toast) => app.say(toast.text, toast.kind)),
            enabled: () => syncStore.canSync,
        },
    });

    let now = $state(Math.floor(Date.now() / 1000));
    const text = $derived(statusText(syncStore.status, now, syncStore.busy));
    const needs = $derived(attention(syncStore.status.needsPerson));

    // A new folder (or none): read the status again.
    $effect(() => {
        void (app.folder?.open === true ? app.folder.root : null);
        untrack(() => void syncStore.refresh());
    });

    // The status on a timer, faster while a run is going; the clock with it.
    $effect(() => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        let stopped = false;
        const tick = (): void => {
            timer = setTimeout(
                () => {
                    now = Math.floor(Date.now() / 1000);
                    void syncStore.refresh().finally(() => {
                        if (!stopped) tick();
                    });
                },
                untrack(() => syncStore.pollDelay())
            );
        };
        tick();
        return () => {
            stopped = true;
            clearTimeout(timer);
        };
    });
</script>

{#if syncStore.status.available}
    <span class="hidden items-center gap-1 md:inline-flex" data-testid="sync">
        <span class="max-w-48 truncate text-xs text-base-content/60" role="status" data-testid="sync-status" title={needs ?? undefined}>
            {text}{#if needs !== null}<span class="ml-1 text-warning">· {syncStore.status.needsPerson} to check in Ledgeline</span>{/if}
        </span>
    </span>
    <ActionButton action="sync-now" class="btn btn-circle btn-ghost btn-xs">
        <svg
            xmlns="http://www.w3.org/2000/svg"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            class="h-4 w-4 {syncStore.running ? 'animate-spin' : ''}"
            aria-hidden="true"
        >
            <path d="M21 12a9 9 0 0 1-15.5 6.2L3 16" />
            <path d="M3 21v-5h5" />
            <path d="M3 12a9 9 0 0 1 15.5-6.2L21 8" />
            <path d="M21 3v5h-5" />
        </svg>
        <span class="sr-only">Sync now</span>
    </ActionButton>
{/if}
