<script lang="ts">
    // The first entries exactly as they will be written, before anything is.
    // Read when it is opened, and again after an answer moves an account.
    import {settings} from "#lib/stores/settings.svelte.js";
    import TxnDetailBody from "#lib/journal/TxnDetailBody.svelte";
    import {untrack} from "svelte";
    import {counted, newAccounts} from "../bookMapping";
    import {qbJournalStore} from "../qbJournalStore.svelte";

    let {accountNames, startOpen}: {accountNames: readonly string[]; startOpen: boolean} = $props();

    // How it begins; it is the user's from then on.
    // svelte-ignore state_referenced_locally
    let open = $state(startOpen);
    const preview = $derived(qbJournalStore.preview);
    const missing = $derived(qbJournalStore.missing.length);
    const entries = $derived(qbJournalStore.sampleEntries);
    const added = $derived(newAccounts(qbJournalStore.rows, accountNames));

    $effect(() => {
        const url = settings.serverUrl;
        if (open && preview !== null && preview.unmappedAccounts.length === 0 && url !== null) untrack(() => void qbJournalStore.loadSample(url));
    });
</script>

<details bind:open class="rounded-box border border-base-content/10 p-3" data-testid="book-sample">
    <summary class="cursor-pointer text-sm font-semibold tracking-tight">What will be written</summary>
    <div class="mt-2 flex flex-col gap-2">
        {#if preview !== null && preview.mode === "rename" && added.length > 0}
            <p class="text-sm" data-testid="book-new-accounts">
                {counted(added.length, "new account")}, each declared with the name it has in the file:
                <span class="font-mono text-xs text-muted">
                    {added.slice(0, 6).join(", ")}{added.length > 6 ? ` and ${added.length - 6} more` : ""}
                </span>
            </p>
        {/if}
        {#if missing > 0}
            <p class="text-sm text-muted">The entries show here once every name has an account.</p>
        {:else if entries === "failed"}
            <p class="text-sm text-error-text" role="alert">These entries couldn't be read. Close this and open it again to retry.</p>
        {:else if entries === null}
            <p class="text-sm text-muted"><span class="loading loading-xs loading-spinner"></span> Reading the first entries</p>
        {:else if entries.length === 0}
            <p class="text-sm text-muted">There is no new entry to write.</p>
        {:else}
            <p class="text-sm text-muted">The first {counted(entries.length, "entry", "entries")}. Use Review All to go through every one.</p>
            <ul class="grid gap-2 @3xl:grid-cols-2">
                {#each entries as entry, i (i)}
                    <li class="min-w-0 rounded-box bg-base-200/50 p-3" data-testid="book-sample-entry"><TxnDetailBody txn={entry.txn} compact /></li>
                {/each}
            </ul>
        {/if}
    </div>
</details>
