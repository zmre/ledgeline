<!-- The Subscriptions report tab: recurring annual and monthly charges inferred
     from the journal's expense history.

     Unlike the other report tabs this takes no period controls — detection
     always scans a trailing window (24 months) ending at today, so the window is
     stated in the header rather than being adjustable. The window is anchored to
     the browser's local date, not the server's UTC one.

     Each charge is listed in the commodity it was billed in, and each box
     totals per commodity, unless the Commodities control (`c`, offered once
     the charges hold two commodities) shows them in one. The page holds the
     choice, so it lives in the URL and is remembered per ledger.

     The error/loading/data ordering lives in <AsyncSection> — with the data
     branch first, a failed reload left yesterday's detected subscriptions on
     screen with nothing to say so (FE-5). -->
<script lang="ts">
    import {journal} from "#lib/stores/journal.svelte.js";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import CommoditiesControl from "#lib/components/CommoditiesControl.svelte";
    import ConversionNotices from "#lib/components/ConversionNotices.svelte";
    import Refreshing from "#lib/components/Refreshing.svelte";
    import {choiceOffer, commodityQuery, showsChoice, type CommodityChoice} from "#lib/components/commodityChoice.js";
    import type {AmountStyle} from "#lib/domain/types.js";
    import FilterNotes from "#lib/filters/FilterNotes.svelte";
    import {today} from "#lib/reports/periods.js";
    import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
    import {subscriptions, type SubscriptionsQuery} from "#lib/stores/subscriptions.svelte.js";
    import SubscriptionsBox from "./SubscriptionsBox.svelte";

    let {
        serverUrl,
        styles,
        choice,
        onCommodities,
    }: {
        serverUrl: string | null;
        styles: ReadonlyMap<string, AmountStyle>;
        /** The tab's Commodities choice, held by the page. */
        choice: CommodityChoice;
        /** Hears each choice made in the control. */
        onCommodities: (choice: CommodityChoice) => void;
    } = $props();

    const query = $derived<SubscriptionsQuery>({asOf: today(), ...commodityQuery(choice), ...reportFilter.param});

    // Refetched when the journal changes (a refresh, an edit on disk), too.
    $effect(() => {
        void journal.changes;
        const url = serverUrl;
        const current = query;
        if (url === null) return;
        void subscriptions.load(url, current);
    });

    /** The held report's offer, so the control stays put while a choice loads, and while the engine refuses one (`choiceOffer`). */
    const commodities = $derived(choiceOffer(subscriptions.value?.commodities, subscriptions.status, subscriptions.error));
    const offer = $derived(commodities.offer);
</script>

<div class="flex flex-col gap-4" data-testid="subscriptions-panel">
    {#if showsChoice(offer, choice)}
        <div class="flex flex-wrap items-end gap-x-4 gap-y-2 rounded-box bg-base-200 px-3 py-2" data-testid="subs-controls">
            <div class="form-control min-w-0">
                <span class="label-text mb-1 block text-xs text-muted" aria-hidden="true">Commodities</span>
                <CommoditiesControl {offer} {choice} onChoose={onCommodities} openKey="c" refusal={commodities.refusal} />
            </div>
        </div>
    {/if}
    <ConversionNotices meta={subscriptions.value?.meta} />
    <Refreshing busy={subscriptions.refreshing} class="flex flex-col gap-4">
        <AsyncSection
            view={subscriptions.view}
            value={subscriptions.value}
            error={subscriptions.error}
            testid="subscriptions-error"
            label="subscriptions"
            loadingLabel="Loading subscriptions"
            onRetry={() => void subscriptions.load(serverUrl ?? "", query)}
        >
            {#snippet children(report)}
                <FilterNotes filter={report.filter} />
                <div class="text-xs text-muted">
                    Recurring charges detected in <span class="font-medium text-base-content/80">{report.lookbackStart} → {report.asOf}</span>
                </div>

                <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
                    <SubscriptionsBox
                        title="Annual Subscriptions"
                        cadence="annual"
                        rows={report.annual}
                        totals={report.annualTotals}
                        {styles}
                        lookbackStart={report.lookbackStart}
                        testid="subs-box-annual"
                    />
                    <SubscriptionsBox
                        title="Monthly Subscriptions"
                        cadence="monthly"
                        rows={report.monthly}
                        totals={report.monthlyTotals}
                        {styles}
                        lookbackStart={report.lookbackStart}
                        testid="subs-box-monthly"
                    />
                </div>

                <p class="text-xs text-muted">
                    A charge is counted when it repeats at a steady price on a consistent day — so variable bills (utilities, groceries), one-off purchases, and
                    anything matching <code class="text-muted">mortgage</code> are left out. A charge that stops is treated as cancelled and dropped, but only once
                    the account paying it has newer activity — so an account you haven't imported lately keeps its subscriptions. Click any row to see its transactions
                    in the journal.
                </p>
                <p class="text-xs text-muted">
                    To overrule any of that, tag a transaction's comment: <code class="text-muted">subscription:true</code> puts that payee on the list whatever
                    the amounts do, and <code class="text-muted">subscription:false</code> takes it off. If the comment already has a tag, separate them with a
                    comma (<code class="text-muted"> category:infra, subscription:true </code>) — a tag's value runs to the next comma, so without one the new
                    tag is swallowed by the previous one.
                </p>
            {/snippet}
        </AsyncSection>
    </Refreshing>
</div>
