<!-- Everything about protected books that an app's root layout mounts, once:
     the unlock page over whatever is up, Lock Books' key, menu item and
     questions, and the quiet notes about a file that is read-only or nearly
     full. Draws nothing for ordinary books. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {LOCK_KEYS, listenForMenuLock} from "./keys.js";
    import {HELP_URL, room} from "./lockedBooks.js";
    import LockQuestionDialog from "./LockQuestionDialog.svelte";
    import type {LockedBooks} from "./store.svelte.js";
    import UnlockPage from "./UnlockPage.svelte";

    let {
        store,
        onUnlockPage,
        apart = false,
        ownKey = false,
    }: {
        store: LockedBooks;
        /** The unlock page's own address is up. */
        onUnlockPage: boolean;
        /** The page that is up has nothing to do with the open books (a new ledger's). */
        apart?: boolean;
        /** The app has Lock Books among its own actions. */
        ownKey?: boolean;
    } = $props();

    // `always`: from inside a field and over an open dialog, as the menu item works.
    if (!untrack(() => ownKey))
        registerKeys({
            id: "lock-books",
            priority: PRIORITY.app,
            bindings: [{keys: LOCK_KEYS, label: "Lock the books", group: "Global", always: true, enabled: () => store.canLock, run: () => void store.lock()}],
        });
    $effect(() => listenForMenuLock(() => void store.lock()));
    // Before the store first asks, below.
    $effect(() => {
        const now = apart;
        untrack(() => store.setApart(now));
    });
    $effect(() => {
        if (!store.reachable) return;
        return untrack(() => store.start());
    });

    const covered = $derived(!apart && store.covers(onUnlockPage));
    // Nothing to ask: a reload of the page after unlocking, say.
    $effect(() => {
        const state = store.status?.state;
        if (onUnlockPage && !store.leaving && !store.working && (state === "none" || state === "open")) untrack(() => store.leaveUnlockPage());
    });

    // Once each time the app starts: a page loaded again doesn't repeat them.
    const DISMISSED = "ledgeline.lockedBooks.dismissed";
    const read = (): readonly string[] => (sessionStorage.getItem(DISMISSED) ?? "").split(",");
    let dismissed = $state.raw(read());
    const note = $derived.by(() => {
        const status = store.status;
        if (status?.state !== "open") return null;
        if (status.readOnly) return {id: "readOnly", text: "This file was made read-only, so you can look but not change anything.", help: "How to fix this"};
        if (status.left !== null) return {id: "left", text: `This protected file is nearly full: ${room(status.left)} left.`, help: "How to make a bigger one"};
        return null;
    });
    function dismiss(id: string): void {
        dismissed = [...dismissed, id];
        sessionStorage.setItem(DISMISSED, dismissed.join(","));
    }
</script>

{#if covered}
    <UnlockPage {store} />
{:else}
    {#if note !== null && !dismissed.includes(note.id)}
        <div class="toast toast-start z-40 max-w-full print:hidden">
            <div class="alert max-w-md alert-warning" role="status" data-testid="locked-books-note">
                <span class="min-w-0 grow whitespace-normal">
                    {note.text}
                    <a class="link" href={HELP_URL} target="_blank" rel="noopener noreferrer external">{note.help} ↗</a>
                </span>
                <button type="button" class="btn shrink-0 btn-sm" onclick={() => dismiss(note.id)}>Dismiss</button>
            </div>
        </div>
    {/if}
    {#if store.question !== null}<LockQuestionDialog {store} question={store.question} />{/if}
{/if}
