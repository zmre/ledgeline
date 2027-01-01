<!-- Settings → Accounts (`g a`): the editor
     Ledgeline shows in Settings → Accounts (`#ui/accounts`), with Tracking
     always open, the tracker suggestions on, and Metrics as where goals are
     edited. A journal chooser sits on top; it starts on the folder's own
     journal (`[reporter] journal`, else the only standalone journal, else the
     first: the server's order), never on the last report's. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {SvelteSet} from "svelte/reactivity";
    import type {AccountsEditorConfig} from "#ui/accounts/api.js";
    import type {AccountListing} from "#ui/accounts/types.js";
    import AccountsEditor from "#ui/accounts/ui/AccountsEditor.svelte";
    import RefreshFailed from "#ui/components/RefreshFailed.svelte";
    import {goTab} from "#lib/nav.js";
    import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
    import {accountsApi, fetchAccountListing} from "#lib/track/accountsHost.js";
    import {track} from "#lib/track/store.svelte.js";

    let listing = $state<AccountListing | null>(null);
    let journal = $state<string | null>(null);
    let error = $state<string | null>(null);
    let dirty = $state(false);
    $effect(() => holdUnsaved({what: "the accounts", dirty: () => dirty}));
    // Dismissed suggestions last this session (Reporter keeps no per-folder settings file).
    const dismissed = new SvelteSet<string>();

    /** Numbers the reads: an answer for an older one (another journal's, say) is dropped. */
    let loadSeq = 0;

    async function load(): Promise<void> {
        const seq = ++loadSeq;
        try {
            const loaded = await fetchAccountListing(track.today(), journal);
            if (seq !== loadSeq) return;
            listing = loaded.listing;
            journal = loaded.journal;
            error = null;
        } catch (e) {
            if (seq !== loadSeq) return;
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
            label: "Metrics",
            run: (account) => goTab("metrics", {tracker: account, ...(journal === null ? {} : {journal})}),
        },
        onDirtyChange: (d) => (dirty = d),
        reload: () => void load(),
    };

    // The chooser lists Track's journals (the folder's, in the server's order).
    const journals = $derived(track.list?.journals ?? (journal === null ? [] : [journal]));

    function choose(next: string): void {
        if (next === journal) return;
        journal = next;
        listing = null;
        void load();
    }

    onMount(() => {
        if (untrack(() => track.list === null)) void track.load();
        void load();
    });

    // A journal changed on disk: re-read, unless edits are waiting to be saved.
    $effect(() => {
        if (track.changes === 0) return;
        if (untrack(() => !dirty && listing !== null)) void load();
    });
</script>

<section class="flex min-h-0 flex-1 flex-col gap-3" aria-label="Accounts" data-testid="accounts-area">
    <div class="flex flex-wrap items-center gap-2">
        <label class="flex min-w-0 items-center gap-2 text-sm" for="accounts-journal">Journal</label>
        <select
            id="accounts-journal"
            class="select max-w-full min-w-0 select-sm"
            value={journal ?? ""}
            disabled={journals.length < 2 || dirty}
            title={dirty ? "Save or discard your changes first" : undefined}
            onchange={(e) => choose(e.currentTarget.value)}
            data-testid="accounts-journal"
        >
            {#each journals as j (j)}<option value={j}>{j}</option>{/each}
        </select>
    </div>
    {#if error !== null && listing === null}
        <p class="text-error" role="alert">
            {error} <button type="button" class="btn btn-xs" data-control onclick={() => void load()}>Try again</button>
        </p>
    {:else if listing === null}
        <p class="text-base-content/60">Reading your accounts…</p>
    {:else}
        <RefreshFailed error={error === null ? null : new Error(error)} onRetry={() => void load()} />
        <AccountsEditor {listing} {api} {config} />
    {/if}
</section>
