<script lang="ts">
    // Journal route: filter bar and insights panel mount
    // above the virtualized transaction table; the totals footer stays pinned.
    // On mount (and whenever a server URL is first configured) → journal.refresh().
    import {onMount, untrack} from "svelte";
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {expandKeyOf, recognitionExpand} from "#lib/journal/recognitionExpand.svelte.js";
    import ErrorToast from "#ui/components/ErrorToast.svelte";
    import {styleOf} from "#lib/format/amounts.js";
    import {downloadBlob} from "#ui/export/download.js";
    import ExportMenu from "#lib/journal/ExportMenu.svelte";
    import {LedgelineApi} from "#lib/api/native.js";
    import ChangeBar from "#lib/journal/ChangeBar.svelte";
    import RuleFromEdit from "#lib/journal/RuleFromEdit.svelte";
    import {followUps} from "#lib/journal/followUps.svelte.js";
    import FilterBar from "#lib/filters/FilterBar.svelte";
    import {startUrlSync} from "#lib/filters/urlSync.js";
    import InsightsPanel from "#lib/insights/InsightsPanel.svelte";
    import TotalsFooter from "#lib/journal/TotalsFooter.svelte";
    import TransactionTable from "#lib/journal/TransactionTable.svelte";
    import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
    import MatchOverlay from "#lib/matching/ui/MatchOverlay.svelte";
    import RecognitionOverlay from "#lib/accrual/ui/RecognitionOverlay.svelte";
    import ReviewOverlay from "#lib/review/ui/ReviewOverlay.svelte";
    import {reviewLaunch} from "#lib/review/ui/launch.svelte.js";
    import {footerNoun, periodLabel} from "#lib/journal/rowModel.js";
    import {effectivePin} from "#lib/journal/runningBalance.js";
    import {debitCreditFooter} from "#lib/journal/debitCreditFooter.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {filters, localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {running} from "#lib/stores/running.svelte.js";
    import {matches} from "#lib/stores/matches.svelte.js";
    import {onServerReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";

    const period = $derived(periodLabel(filters.value.from, filters.value.to));

    // The journal VIEW follows (server, generation, filter): rows, totals and
    // charts are fetched from the engine for exactly what is on screen.
    // A generation change — an edit, a file change the poll noticed —
    // re-reads the same view; a filter change asks for a different one.
    //
    // A pinned running balance rides along on the rows: the explicit pin, or
    // with the automatic running balance on, the one selected account. An account
    // the engine refuses (a stale `bal=` link) is dropped from the request
    // rather than left to fail every block; the pin chip says why.
    //
    // With the accrual helpers on, the rows carry the recognition
    // mode (the chip) and the expanded months; a new filter collapses them.
    // With the helpers off nothing extra is sent.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        const filter = filters.value;
        untrack(() => recognitionExpand.follow(expandKeyOf(filter)));
        // The calendar draws transactions on days, so a month's group would
        // read as its latest entry: there, Grouped shows every entry.
        const mode = filter.calendar === true && settings.recognitionRows === "group" ? "show" : settings.recognitionRows;
        const recognition = accrual.enabled ? {mode, expand: recognitionExpand.months} : null;
        if (serverUrl === null || generation === null) return;
        const pin = effectivePin(filter, settings.journalAutoRunning);
        journalView.sync(
            serverUrl,
            generation,
            filter,
            pin === null || running.refused(pin.account) ? null : {account: pin.account, commodity: pin.commodity},
            recognition
        );
    });

    // The accrual gate, in step with the journal: whether the
    // chip, the group rows and the Recognition button exist at all.
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        if (serverUrl === null || generation === null) return;
        untrack(() => void accrual.sync(serverUrl, generation));
    });

    // The pin's facts — its commodities and assertions, for the chip and the
    // marks — follow (server, generation, pinned account). A derived string, so
    // filter changes that keep the pin do not refetch them.
    const pinnedAccount = $derived(effectivePin(filters.value, settings.journalAutoRunning)?.account ?? null);
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        const account = pinnedAccount;
        if (serverUrl === null || generation === null || account === null) return;
        void running.load(serverUrl, {account, generation});
    });
    const count = $derived(journalView.total ?? 0);
    /** A collapsed transfer pair is one row: with any, the footer counts rows, not transactions. */
    /** A month of recognition entries is one row too — "rows" only when the engine says the view folds some. */
    const noun = $derived(footerNoun(journalView.summary, journalView.query?.pin != null));
    const hiddenRecognition = $derived(journalView.summary?.recognitionHidden ?? 0);
    const total = $derived(journalView.summary?.visibleNet ?? []);
    /** Whether the table draws Debit and Credit columns (bound from it). */
    let debitCreditShown = $state(false);
    const debitCredit = $derived(debitCreditShown ? debitCreditFooter(journalView.summary?.debitCredit ?? [], filters.value.accounts) : null);

    /** `journal-all-dates.<ext>`, or `journal-<from>-to-<to>.<ext>`: the date filter the file holds. Inside a report's filter, `journal-filtered-…`. */
    function exportFilename(extension: string): string {
        const {from, to, within} = filters.value;
        const name = within === undefined ? "journal" : "journal-filtered";
        return from === null && to === null ? `${name}-all-dates.${extension}` : `${name}-${from ?? "start"}-to-${to ?? "end"}.${extension}`;
    }

    /**
     * Download exactly what the table shows — the date, account and search
     * filters already applied — as a QuickBooks-style journal an accountant can
     * work from. The builder (and exceljs) load on first click only.
     */
    async function exportJournal(): Promise<void> {
        const {exportJournalXlsx} = await import("#lib/export/journalXlsx.js");
        const styles = journal.reportStyles;
        const {within} = filters.value;
        const filename = exportFilename("xlsx");
        // Oldest first, as a journal is read (the table shows newest first): the
        // engine pages the filtered view in exactly that order.
        const ordered = await journalView.allViewRows();
        // With a pin, the export carries the Change and Balance columns too: it
        // is "exactly what the table shows", and the table shows them.
        const pin = journalView.query?.pin ?? null;
        const runningColumns =
            pin === null
                ? undefined
                : {account: pin.account, byIndex: new Map(ordered.flatMap((row) => (row.running == null ? [] : [[row.txn.index, row.running] as const])))};
        await exportJournalXlsx(
            ordered.map((row) => row.txn),
            (commodity) => styleOf(styles, commodity),
            {title: journal.title, period: within === undefined ? period : `Only: ${within} · ${period}`, running: runningColumns},
            filename
        );
    }

    /**
     * The same transactions as a plain hledger journal, written by the engine
     * (canonical names, the directives it needs, elided amounts kept blank):
     * `hledger -f` reads it as the same books.
     */
    async function exportHledgerJournal(): Promise<void> {
        const query = journalView.query;
        if (query === null) return;
        const text = await new LedgelineApi(query.serverUrl).journalHledger(query.filter, localToday());
        const {within} = query.filter;
        downloadBlob(exportFilename("journal"), "text/plain", within === undefined ? text : `; Only: ${within}\n${text}`);
    }

    /**
     * The journal could not be loaded and there is nothing held over from a
     * previous load.
     *
     * Everything below summarizes the journal, and an empty journal is a
     * perfectly valid input to all of it — so a failed load used to fall
     * through to the happy path and describe itself as a clean, empty journal:
     * "No transactions match the current filters" (a causal claim about the
     * filters that is simply untrue), Income / Expenses / Net all `$0.00` with
     * Net in success green, "0 transactions" in the footer. Only a corner toast
     * said otherwise (FE-5b). A load that failed AFTER data arrived is
     * different and keeps the old rows plus that toast, which is the intended
     * stale-but-labelled behaviour.
     */
    const loadFailed = $derived(journal.status === "error" && journal.generation === null);

    // Restore filters from ?from=&to=&acct=&q= once, then mirror changes to the
    // URL (debounced replaceState). onMount's return value is its cleanup.
    onMount(() => startUrlSync());

    // Keyed on the server nonce, not just the URL: reconnecting usually leaves
    // the URL identical (the engine restarted on the same port), and latching on
    // the URL alone is why a reconnect never re-probed (FE-5d). `onServerReady`
    // owns that latch now, for all three pages.
    // The write-route probe (`editing.probe`) lives in the layout: Holdings and
    // the Problems drawer gate on `editing.canEdit` too, and a page opened
    // directly (a reload, a bookmark) never ran this one.
    onServerReady(() => void journal.refresh());
</script>

<svelte:head><title>Ledgeline — Journal</title></svelte:head>

<!-- From `md` the page is at least one window tall (`--ll-journal-page`): the
     window less the chrome above <main> (`--ll-chrome-top`: the HTML header, or
     the iOS app's native bar) and 4rem of padding and gaps. With Insights closed
     it is exactly that, and only the transaction list scrolls.
     Below `md` the filter bar and insights alone are taller than a phone, and
     a fixed height squeezed the list to nothing; there the page scrolls and the
     list (TransactionTable) scrolls with it. -->
<div class="flex flex-col gap-3 [--ll-journal-page:calc(100dvh-4rem-var(--ll-chrome-top))] md:min-h-(--ll-journal-page)">
    <FilterBar accountNames={journal.accountNames} />

    <!-- The summaries are suppressed rather than fed an empty journal: zeroes
         computed from nothing are indistinguishable from zeroes computed from a
         journal that really nets to zero. -->
    {#if !loadFailed}
        <InsightsPanel />
    {/if}

    <!-- The list and its totals. Open, Insights takes most of a laptop's window,
         so from `md` they get a window's height of their own and the page
         scrolls to them; closed, they fill what the page has left. -->
    <div class={["flex shrink-0 grow flex-col gap-3", settings.insightsOpen && !loadFailed && "md:min-h-(--ll-journal-page)"]} data-testid="journal-list-frame">
        {#if loadFailed}
            <div class="flex grow items-center justify-center" data-testid="journal-error">
                <!-- `flex` before `flex-col`: `.alert` is a grid with
                 `grid-auto-flow:column`, so `flex-col` alone leaves the
                 headline, the message and the button as three thin columns.
                 See `routes/alertStacking.test.ts`. -->
                <div class="alert flex max-w-xl flex-col items-start gap-2 rounded-box px-4 py-3 text-sm alert-error" role="alert">
                    <span class="font-semibold">Couldn't load the journal — no transactions were read.</span>
                    <span class="break-words">{journal.error ?? "unknown error"}</span>
                    <button type="button" class="btn btn-sm" onclick={() => void journal.refresh({force: true})}>Retry</button>
                </div>
            </div>
        {:else if journal.generation === null}
            <div class="flex grow items-center justify-center" aria-label="Loading transactions">
                <span class="loading loading-lg loading-spinner"></span>
            </div>
        {:else}
            <TransactionTable bind:debitCreditShown />
        {/if}

        {#if !loadFailed}
            <TotalsFooter {count} {period} {total} {noun} {hiddenRecognition} {debitCredit}>
                {#snippet actions()}
                    {#if count > 0}
                        <ExportMenu runXlsx={exportJournal} runJournal={exportHledgerJournal} />
                    {/if}
                {/snippet}
            </TotalsFooter>
        {/if}
    </div>
</div>

<!-- The review overlay: mounted while a run is open, so its modal key layer exists exactly then.
     It is the transaction editor too: the txnModal store opens it on one transaction, or on a blank one. -->
{#if matches.open}
    <!-- Find Matches: the same kind of layer, opened from the table's toolbar. -->
    <MatchOverlay />
{:else if accrual.open}
    <!-- Recognition: Due, Needs a schedule, Invoices. "Open in editor" closes it, then opens the editor. -->
    <RecognitionOverlay onEdit={(index) => txnModal.openEdit(index)} />
{:else if reviewLaunch.kind !== null}
    <ReviewOverlay kind={reviewLaunch.kind} />
{:else if txnModal.open}
    {#key txnModal.nonce}
        <ReviewOverlay kind={txnModal.mode} index={txnModal.targetIndex} />
    {/key}
{/if}

<ChangeBar />
{#if followUps.rule !== null}
    <RuleFromEdit draft={followUps.rule} onClose={() => followUps.closeRule()} />
{/if}

{#if editing.conflict}
    <div class="toast toast-center toast-top z-40">
        <div class="alert alert-warning">
            <span>The journal changed on disk — the view was refreshed. Re-apply your edit if needed.</span>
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

<!-- Stale-data case only: when the load failed with nothing to show, the panel
     above says so in full and this would just repeat it. -->
<ErrorToast message={journal.status === "error" && !loadFailed ? journal.error : null} onRetry={() => void journal.refresh({force: true})} />
