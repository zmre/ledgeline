<!-- What is owed in one commodity: the outstanding bar on its
     axis (`OutstandingBar`, with its legend), the total as the page's hero
     figure with its caption to the bar's right, and the aging buckets as a
     compact aligned list beside it: name, amount and count per row, each a
     link to its range (`aged=`). The list is the bar's table view: every
     number is printed. A swatch per row (warning for Current, error for the
     overdue buckets, as in the bar) is identity beside the words, never
     instead of them.

     Under them, in accrual books, how the total makes the receivable
     balance: "Outstanding $X · unapplied credits −$Y · receivable balance
     $Z" (and what can't be itemised), and how many invoices were settled
     without a link.

     Every link carries the commodity. What the invoice list can't show
     (receivables booked without an invoice file here) is said, in a
     disclosure that explains it; a figure that is all of that opens the
     disclosure instead of an empty list (`#unfiled-<commodity>`, which other
     tiles link to as well).

     Narrow widths (container queries, which follow the UI scale): the bar
     takes the whole row and the total and the list go under it, side by
     side from `@md`, stacked below that. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {bucketName, count, listable, listHref, matchingText, unfiledHash, type CommodityView, type Matching} from "#lib/dashboard.js";
    import OutstandingBar from "./OutstandingBar.svelte";

    let {
        view,
        listBase,
        hero = true,
        matching = "invoice-tag",
    }: {
        view: CommodityView;
        /** The invoice list's URL, resolved (`/app/invoices`). */
        listBase: string;
        /** The first commodity's total is the page's one hero figure; the others are smaller. */
        hero?: boolean;
        /** How unlinked payments are matched (the dashboard's `matching`). */
        matching?: Matching;
    } = $props();

    const owed = $derived(view.outstanding.count > 0);
    const commodity = $derived(view.commodity);
    const hash = $derived(unfiledHash(view.commodity));
    const explainId = $derived(hash.slice(1));
    const credits = $derived(view.unapplied.count > 0);
    const implicit = $derived(view.matched.number + view.matched.fifo);

    // The explanation opens when a link names it (`#unfiled-$`), here or from another tile.
    let explain: HTMLDetailsElement | null = $state(null);
    function openFromHash(): void {
        if (explain === null || location.hash !== hash) return;
        explain.open = true;
        explain.scrollIntoView({block: "nearest"});
        explain.querySelector("summary")?.focus();
    }
    onMount(() => {
        openFromHash();
        window.addEventListener("hashchange", openFromHash);
        return () => window.removeEventListener("hashchange", openFromHash);
    });
    const unfiledHref = $derived(hash);
</script>

<!-- eslint-disable svelte/no-navigation-without-resolve -- every href is built on listBase, which the page resolves -->
<section
    class="@container flex flex-col gap-4 rounded-box border border-base-300 bg-base-100 p-4"
    aria-labelledby="owed-{view.commodity}"
    data-testid="receivables-panel"
    data-commodity={view.commodity}
>
    <h2 id="owed-{view.commodity}" class="text-sm font-medium text-base-content/70">
        Outstanding{hero ? "" : ` in ${view.commodity}`}
    </h2>
    <div class="flex flex-col gap-6 @5xl:flex-row @5xl:items-start">
        <div class="min-w-0 @5xl:flex-1">
            <OutstandingBar {view} {listBase} />
        </div>
        <div class="flex flex-col gap-5 @md:flex-row @md:items-start @md:gap-6">
            <!-- The hero figure: proportional digits at display size (dataviz), a link to everything owed, its caption under it.
                 Display size is text-5xl's 3rem, or less when the panel is too narrow for it (a phone at a large UI scale). -->
            <div class="flex flex-col @md:min-w-40 @5xl:items-end @5xl:text-right">
                <a
                    class="link font-semibold tracking-tight link-hover {hero ? 'text-[length:min(3rem,16cqi)] leading-none' : 'text-3xl'}"
                    href={listable(view.outstanding, view.unfiled) ? listHref(listBase, {status: "open", commodity}) : unfiledHref}
                    aria-label="Outstanding: {view.outstanding.text}, {count(view.outstanding.count, 'item')}"
                    data-testid="dashboard-total"
                >
                    {view.outstanding.text}
                </a>
                <span class="text-sm text-base-content/70">Total outstanding</span>
                <span class="text-xs text-base-content/60" data-testid="dashboard-total-count">
                    {owed ? count(view.outstanding.count, "item") + " owed" : "Nothing owed"}
                </span>
            </div>
            <section class="min-w-0 @md:w-64 @md:border-l @md:border-base-300 @md:pl-6" aria-labelledby="aging-{view.commodity}">
                <h3 id="aging-{view.commodity}" class="mb-1 text-xs font-medium text-base-content/60">Aging</h3>
                <ul class="flex flex-col" data-testid="aging">
                    {#each view.buckets as bucket (bucket.key)}
                        {@const late = bucket.key !== "current"}
                        <li data-testid="aging-row" data-key={bucket.key}>
                            {#snippet row()}
                                <span class="inline-block h-2 w-2 shrink-0 rounded-full {late ? 'bg-error' : 'bg-warning'}" aria-hidden="true"></span>
                                <span class="min-w-0 flex-1 truncate">{late ? `${bucket.label} days` : "Current"}</span>
                                <span class="font-medium tabular-nums">{bucket.text}</span>
                                <span class="w-6 text-right text-xs text-base-content/60 tabular-nums">{bucket.count}</span>
                            {/snippet}
                            {#if bucket.count > 0}
                                {@const notListed = bucket.unfiled.count > 0 ? `; ${count(bucket.unfiled.count, "item")} not in the invoice list` : ""}
                                <a
                                    class="-mx-2 flex items-center gap-2 rounded px-2 py-1 text-sm hover:bg-base-200 focus-visible:outline-2 focus-visible:outline-base-content motion-reduce:transition-none"
                                    href={listable(bucket, bucket.unfiled) ? listHref(listBase, {aged: bucket.key, commodity}) : unfiledHref}
                                    aria-label="{bucketName(bucket)}: {bucket.text}, {count(bucket.count, 'item')}{notListed}"
                                    title="{bucketName(bucket)}: {bucket.text}, {count(bucket.count, 'item')}{notListed}"
                                >
                                    {@render row()}
                                </a>
                            {:else}
                                <div class="-mx-2 flex items-center gap-2 px-2 py-1 text-sm text-base-content/60">{@render row()}</div>
                            {/if}
                        </li>
                    {/each}
                </ul>
            </section>
        </div>
    </div>
    {#if view.balance !== null && (credits || view.not_itemised !== null)}
        <p class="text-sm text-base-content/70 tabular-nums" data-testid="dashboard-balance">
            Outstanding {view.outstanding.text}
            {#if credits}
                · unapplied credits <span data-testid="dashboard-unapplied">−{view.unapplied.text}</span>
            {/if}
            {#if view.not_itemised !== null}
                · not itemised {view.not_itemised.text}
            {/if}
            · receivable balance <span class="font-medium" data-testid="dashboard-receivable-balance">{view.balance.text}</span>
        </p>
    {/if}
    {#if implicit > 0}
        <p class="text-xs text-base-content/60" data-testid="dashboard-matched">
            Settled without a link:
            {[
                view.matched.number > 0 ? `${count(view.matched.number, "invoice")} by invoice number` : null,
                view.matched.fifo > 0 ? `${count(view.matched.fifo, "invoice")} oldest first` : null,
            ]
                .filter((part) => part !== null)
                .join(", ")}.
        </p>
    {/if}
    {#if view.unfiled.count > 0}
        <details id={explainId} bind:this={explain} class="text-xs text-base-content/60" data-testid="dashboard-unfiled">
            <summary class="cursor-pointer rounded focus-visible:outline-2 focus-visible:outline-base-content">
                {view.unfiled.text} of it ({count(view.unfiled.count, "item")}) isn't in the invoice list. Why?
            </summary>
            <div class="mt-2 flex flex-col gap-1 pl-4">
                <p>
                    These receivables were booked in the journal without an invoice file in this books folder: an import from another app, an opening balance,
                    or an invoice Ledgeline booked. They count here, as in Ledgeline, so the figures add up to the receivable balance, but the invoice list
                    shows invoice files only.
                </p>
                <p>{matchingText(matching)} Change this under Settings → Payments.</p>
                <p>To see them, open the receivable account in Ledgeline's journal, or run <code>hledger register</code> on it.</p>
            </div>
        </details>
    {/if}
</section>
