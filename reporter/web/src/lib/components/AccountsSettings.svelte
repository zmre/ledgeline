<!-- Reporter's Accounts area (`g a`, plan 57 §6.1): the editor Ledgeline
     shows in Settings → Accounts (`#ui/accounts`), with Tracking always open,
     the tracker suggestions on, and Track as where goals are edited. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {SvelteSet} from "svelte/reactivity";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import type {AccountsEditorConfig} from "#ui/accounts/api.js";
    import type {AccountListing} from "#ui/accounts/types.js";
    import AccountsEditor from "#ui/accounts/ui/AccountsEditor.svelte";
    import {app} from "#lib/app.svelte.js";
    import {accountsApi, fetchAccountListing} from "#lib/track/accountsHost.js";
    import {track} from "#lib/track/store.svelte.js";

    let listing = $state<AccountListing | null>(null);
    let journal = $state<string | null>(null);
    let error = $state<string | null>(null);
    let dirty = $state(false);
    // Dismissed suggestions last this session (Reporter keeps no per-folder settings file).
    const dismissed = new SvelteSet<string>();

    async function load(): Promise<void> {
        try {
            const loaded = await fetchAccountListing(track.today(), journal);
            listing = loaded.listing;
            journal = loaded.journal;
            error = null;
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        }
    }

    const api = accountsApi(() => journal);

    const config: AccountsEditorConfig = {
        app: "reporter",
        keyGroup: "Accounts",
        get today() {
            return track.today();
        },
        get dismissed() {
            return [...dismissed];
        },
        onDismiss: (key) => dismissed.add(key),
        goalLink: {
            label: "Track",
            run: (account) => {
                const base = resolve("/track");
                const query = new URLSearchParams({tracker: account, ...(journal === null ? {} : {journal})}).toString();
                // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
                void goto(`${base}?${query}`);
            },
        },
        onDirtyChange: (d) => (dirty = d),
        reload: () => void load(),
    };

    onMount(() => {
        void app.select(null);
        void load();
    });

    // A journal changed on disk: re-read, unless edits are waiting to be saved.
    $effect(() => {
        if (track.changes === 0) return;
        if (untrack(() => !dirty && listing !== null)) void load();
    });
</script>

<svelte:head><title>Accounts — Ledgeline Reporter</title></svelte:head>

<section class="flex min-h-0 flex-1 flex-col gap-3 overflow-auto p-4" aria-label="Accounts" data-testid="accounts-area">
    <div class="flex items-center gap-2">
        <h2 class="mr-auto text-lg font-semibold">Accounts</h2>
        {#if journal !== null}<span class="text-sm text-base-content/60">{journal}</span>{/if}
    </div>
    {#if error !== null}
        <p class="text-error" role="alert">{error}</p>
    {:else if listing === null}
        <p class="text-base-content/60">Reading your accounts…</p>
    {:else}
        <AccountsEditor {listing} {api} {config} />
    {/if}
</section>
