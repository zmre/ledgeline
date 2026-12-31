<script lang="ts">
    // Reconcile: check an account against its statement. Which account
    // (AccountPicker), what the statement says (StatementForm), ticking what is
    // on it (TickSheet), done (FinishedView), and the way back in when a
    // finished statement stops matching (ChangedView). The address holds the
    // account, so Back and reload land where they should; what is ticked is
    // kept by the store (`reconcile/sheet.svelte.ts`).
    import {untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {page} from "$app/state";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import ChangeBar from "#lib/journal/ChangeBar.svelte";
    import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
    import {accounts} from "#lib/reconcile/accounts.svelte.js";
    import {readTarget, reconcileHref} from "#lib/reconcile/href.js";
    import {sheet} from "#lib/reconcile/sheet.svelte.js";
    import AccountPicker from "#lib/reconcile/ui/AccountPicker.svelte";
    import ChangedView from "#lib/reconcile/ui/ChangedView.svelte";
    import FinishedView from "#lib/reconcile/ui/FinishedView.svelte";
    import StatementForm from "#lib/reconcile/ui/StatementForm.svelte";
    import TickSheet from "#lib/reconcile/ui/TickSheet.svelte";
    import {accountName, longDay} from "#lib/reconcile/words.js";
    import ReviewOverlay from "#lib/review/ui/ReviewOverlay.svelte";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {lastChange} from "#lib/stores/lastChange.svelte.js";
    import {loadJournalWhenReady} from "#lib/stores/serverWatch.svelte.js";

    const DOCS = "https://zmre.github.io/ledgeline/journal/reconciling/";
    const today = localToday();

    loadJournalWhenReady();

    const target = $derived(readTarget(page.url.searchParams));
    const picking = $derived(target.account === undefined);
    /** The address as one value: anything that isn't a new address must not open the statement again. */
    const address = $derived(JSON.stringify([target.account, target.commodity, target.date, target.reopen, target.changed]));
    const ready = $derived(accounts.data !== null);
    const canFinish = $derived(accounts.data?.canFinish ?? false);
    const session = $derived(sheet.session);
    const commodity = $derived(target.commodity ?? accounts.find(target.account ?? "")?.commodity ?? journal.dominantCommodity);

    // Where every account stands, read again whenever the books change.
    $effect(() => {
        if (journal.generation === null) return;
        void untrack(() => accounts.load());
    });

    $effect(() => {
        void address;
        if (!ready) return;
        const {account, date, reopen, changed} = untrack(() => target);
        if (account === undefined || changed === true) return;
        untrack(
            () =>
                void sheet.open({account, commodity, date: date ?? accounts.data?.suggestedDate ?? today, reopen: reopen === true, guessed: date === undefined})
        );
        // Leaving keeps what is ticked; the list says so when it is back.
        return () => void sheet.leave().then(() => accounts.load());
    });

    // The books changed, here or in another program: the ticks stay with their entries.
    $effect(() => {
        const generation = journal.generation;
        if (generation === null) return;
        untrack(() => {
            if (sheet.session !== null && sheet.session.generation !== generation) void sheet.refresh();
        });
    });

    // Finish was undone: back to the ticks.
    $effect(() => {
        if (lastChange.notice?.undone === true && untrack(() => sheet.finished) !== null) untrack(() => void sheet.resume());
    });

    // Reconciling ends in a navigation inside the page; the editor goes with it.
    $effect(() => () => txnModal.close());

    // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
    const leave = (): void => void goto(reconcileHref());
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
    const seeChanged = (): void => void goto(reconcileHref({account: target.account, commodity, changed: true}));

    const loadFailed = $derived(journal.status === "error" && journal.generation === null);
</script>

<svelte:head><title>Ledgeline — Reconcile</title></svelte:head>
<svelte:window onpagehide={() => sheet.keepOnUnload()} />
<svelte:document onvisibilitychange={() => document.visibilityState === "hidden" && sheet.keepOnUnload()} />

<div class="mx-auto flex w-full max-w-5xl flex-col gap-4 pb-16" data-testid="reconcile-page">
    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        {#if picking || target.account === undefined}
            <h1 class="text-lg font-semibold">Reconcile</h1>
            <a class="ml-auto link text-xs text-muted link-hover" href={DOCS} target="_blank" rel="noopener noreferrer">How it works</a>
        {:else}
            <h1 class="text-lg font-semibold" title={target.account}>{accountName(target.account)}</h1>
            {#if session !== null && sheet.stage === "tick" && sheet.finished === null}
                <span class="text-sm text-base-content/80" data-testid="reconcile-period">
                    {sheet.reopen === null ? "statement ending" : "reopened: statement ending"}
                    {longDay(session.date, today)}
                </span>
            {/if}
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
            <a class="ml-auto link text-xs text-muted link-hover" href={reconcileHref()}>All accounts</a>
        {/if}
    </div>

    {#if loadFailed}
        <div class="alert flex flex-col items-start gap-2 text-sm alert-error" role="alert">
            <span class="font-semibold">Couldn't load the journal.</span>
            <span class="break-words">{journal.error ?? "unknown error"}</span>
            <button type="button" class="btn btn-sm" onclick={() => void journal.refresh({force: true})}>Retry</button>
        </div>
    {:else if target.account === undefined}
        <AccountPicker />
    {:else if target.changed}
        <ChangedView account={target.account} {commodity} {canFinish} onLeave={leave} />
    {:else if sheet.finished !== null}
        <FinishedView finished={sheet.finished} onDone={leave} />
    {:else if session !== null && sheet.stage === "tick"}
        <TickSheet {session} {canFinish} onLeave={leave} onChanged={seeChanged} />
    {:else if session !== null}
        <StatementForm {session} {canFinish} onLeave={leave} />
    {:else if sheet.error !== null || (accounts.data === null && accounts.error !== null)}
        <div class="alert flex flex-col items-start gap-2 text-sm alert-error" role="alert" data-testid="reconcile-error">
            <span class="break-words">{sheet.error ?? accounts.error}</span>
            <button type="button" class="btn btn-sm" onclick={leave}>Pick an account</button>
        </div>
    {:else}
        <div class="h-40 skeleton rounded-box opacity-40" aria-busy="true" aria-label="Loading the statement"></div>
    {/if}
</div>

<!-- The Journal's own editor, for an entry that is missing or wrong. -->
{#if txnModal.open}
    {#key txnModal.nonce}
        <ReviewOverlay kind={txnModal.mode} index={txnModal.targetIndex} />
    {/key}
{/if}

<ChangeBar />

{#if editing.conflict}
    <div class="toast toast-center toast-top z-40">
        <div class="alert alert-warning">
            <span>The journal changed on disk, so that edit wasn't made. Try it again if it is still needed.</span>
            <button type="button" class="btn btn-sm" onclick={() => editing.clearConflict()}>Dismiss</button>
        </div>
    </div>
{/if}
{#if editing.notice !== null}
    <div class="toast toast-end z-40">
        <div class="alert max-w-md alert-error">
            <span class="grow break-words whitespace-pre-wrap">{editing.notice.message}</span>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => editing.clearNotice()}>Dismiss</button>
        </div>
    </div>
{/if}
<ErrorToast message={journal.status === "error" && !loadFailed ? journal.error : null} onRetry={() => void journal.refresh({force: true})} />
