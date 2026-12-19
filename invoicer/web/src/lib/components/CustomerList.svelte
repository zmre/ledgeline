<!-- The customer list: `GET /api/customers` by title, with
     what each owes, whether any of it is overdue, and its last payment.

     A click anywhere on a row opens the customer, except on a link or button
     in it, as the invoice list does: the name is the
     row's one link, for the keyboard and screen readers.

     With `onSort`, Name, Owed, Overdue and Last payment sort
     (SortHeader); rows with something overdue are tinted; with `filtered`, an
     empty list says nothing matches and offers Clear filters.
     Keyboard: `j`/`k` move a row cursor, Enter or `o` opens the
     customer, `g g`/`G` jump to the ends, Escape drops it; `s` sorts by the
     next sortable column and `S` flips the order.

     `cards` (touch-only, below `md`) shows two-line cards
     instead of the table; with `onStep` they swipe (#lib/rowSwipes.ts):
     right for New invoice, left for Edit and Email, a long press opens. -->
<script lang="ts">
    import SwipeCard from "#ui/components/swipe/SwipeCard.svelte";
    import {balanceText, lastPaymentText, type CustomerRow} from "#lib/customers.js";
    import type {ListCursor} from "#ui/ui/listCursor.svelte.js";
    import {CURSOR_ROW, rowKeys} from "#lib/keys/rowKeys.svelte.js";
    import {sortKeys} from "#lib/keys/sortKeys.js";
    import {editorBinding} from "#lib/externalEditor.svelte.js";
    import type {SortDir} from "#lib/listQuery.js";
    import {rowClick} from "#lib/rows.js";
    import {customerSwipe, swipeActions, type CustomerStep} from "#lib/rowSwipes.js";
    import EmptyState from "./EmptyState.svelte";
    import SortHeader from "./SortHeader.svelte";

    let {
        customers,
        href,
        newHref,
        onOpen,
        shown = {sort: "name", dir: "asc"},
        onSort,
        filtered = false,
        onClear,
        cards = false,
        onStep,
    }: {
        customers: CustomerRow[];
        href: (row: CustomerRow) => string;
        /** Where "New customer" goes. */
        newHref: string;
        onOpen?: (row: CustomerRow) => void;
        /** The column the rows are sorted by (by name unless the URL says). */
        shown?: {sort: string; dir: SortDir};
        /** Sort by a column; without it the headers are plain text. */
        onSort?: (column: string) => void;
        filtered?: boolean;
        onClear?: () => void;
        /** Cards instead of the table (touch, narrow). */
        cards?: boolean;
        /** A card's swipe chose `step` for `row`; without it the cards don't swipe. */
        onStep?: (row: CustomerRow, step: CustomerStep) => void;
    } = $props();

    let tableEl = $state<HTMLTableElement | null>(null);
    let cardsEl = $state<HTMLUListElement | null>(null);
    const cursor: ListCursor<CustomerRow> = rowKeys<CustomerRow>({
        id: "customer-list",
        group: "Customers",
        noun: "customer",
        items: () => customers,
        keyOf: (row) => row.path,
        root: () => (cards ? cardsEl : tableEl),
        open: () => onOpen,
        extra: [
            ...sortKeys({group: "Customers", columns: ["name", "owed", "overdue", "last-payment"], shown: () => shown, onSort: () => onSort}),
            editorBinding("Customers", () => (cursor.item === null ? null : {path: cursor.item.path})),
        ],
    });
</script>

{#snippet header(column: string, label: string, align?: "right")}
    {#if onSort !== undefined}
        <SortHeader {column} {label} {shown} {onSort} {align} />
    {:else}
        <th class={align === "right" ? "text-right" : ""}>{label}</th>
    {/if}
{/snippet}

{#if customers.length === 0 && filtered}
    <div class="rounded-box border border-base-300 px-4 py-8 text-center" data-testid="customer-list-no-match">
        <p class="text-base-content/70">No customers match these filters.</p>
        {#if onClear !== undefined}
            <button type="button" class="btn mt-3 btn-outline btn-sm" onclick={onClear} data-testid="customer-list-clear">Clear filters</button>
        {/if}
    </div>
{:else if customers.length === 0}
    <EmptyState
        title="No customers yet"
        text="A customer is a person or organization you bill. Add one here, or tag a contact note you already have as a customer."
        action="New customer"
        href={newHref}
        testid="customer-list-empty"
        actionTestid="customer-list-new"
    />
{:else if cards}
    <ul class="flex flex-col gap-2" bind:this={cardsEl} aria-label="Customers" data-testid="customer-cards">
        {#each customers as row, at (row.path)}
            {@const swipe = swipeActions(customerSwipe(row), (step) => onStep?.(row, step), "customer-swipe")}
            <li data-cursor={cursor.index === at ? "" : undefined} data-testid="customer-card" data-path={row.path}>
                <SwipeCard id={row.path} enabled={onStep !== undefined} leading={swipe.leading} trailing={swipe.trailing} onLongPress={swipe.onLongPress}>
                    <!-- The pointer's shortcut, as a row's; the name's link is the keyboard's and VoiceOver's way in. -->
                    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                    <div
                        class="flex cursor-pointer flex-col gap-1 rounded-box px-3 py-2 {row.account.overdue > 0
                            ? 'bg-error/10'
                            : 'bg-base-200'} {cursor.index === at ? CURSOR_ROW : ''}"
                        onclick={(event) => rowClick(event, onOpen === undefined ? undefined : () => onOpen(row))}
                    >
                        <div class="flex min-w-0 items-baseline gap-2">
                            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the page passes `href` built with resolve() -->
                            <a class="min-w-0 link truncate font-medium link-hover" href={href(row)} data-row-link>{row.title}</a>
                            <span class="shrink-0 text-xs text-base-content/60">{row.kind === "person" ? "Person" : "Organization"}</span>
                            <span class="ml-auto shrink-0 whitespace-nowrap tabular-nums">
                                {#if row.account.balance.length === 0}<span class="text-base-content/60">—</span>{:else}{balanceText(row.account)}{/if}
                            </span>
                        </div>
                        <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-base-content/70">
                            <span class="min-w-0 truncate">{row.billing.email ?? "No billing email"}</span>
                            <span class="ml-auto flex items-center gap-2 whitespace-nowrap">
                                <span class="tabular-nums">{row.invoices} {row.invoices === 1 ? "invoice" : "invoices"}</span>
                                {#if row.account.overdue > 0}
                                    <span class="badge badge-sm badge-error" data-testid="overdue-badge">{row.account.overdue} overdue</span>
                                {/if}
                            </span>
                        </div>
                    </div>
                </SwipeCard>
            </li>
        {/each}
    </ul>
{:else}
    <div class="overflow-x-auto rounded-box border border-base-300">
        <table class="table table-sm" bind:this={tableEl} data-testid="customer-list">
            <thead>
                <tr>
                    {@render header("name", "Name")}
                    <th>Billing email</th>
                    <th class="text-right">Invoices</th>
                    {@render header("owed", "Owed", "right")}
                    {@render header("overdue", "Overdue")}
                    {@render header("last-payment", "Last payment")}
                </tr>
            </thead>
            <tbody>
                {#each customers as row, at (row.path)}
                    <tr
                        class="cursor-pointer {row.account.overdue > 0 ? 'bg-error/8 hover:bg-error/15' : 'hover:bg-base-200'} {cursor.index === at
                            ? CURSOR_ROW
                            : ''}"
                        data-cursor={cursor.index === at ? "" : undefined}
                        data-testid="customer-row"
                        data-path={row.path}
                        onclick={(event) => rowClick(event, onOpen === undefined ? undefined : () => onOpen(row))}
                    >
                        <td class="font-medium">
                            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the page passes `href` built with resolve() -->
                            <a class="link link-hover" href={href(row)} data-row-link>{row.title}</a>
                            <span class="ml-1 text-xs text-base-content/60">{row.kind === "person" ? "Person" : "Organization"}</span>
                            {#if row.billing.name !== row.title}<span class="ml-1 text-xs text-base-content/60">· bills {row.billing.name}</span>{/if}
                        </td>
                        <td class="text-sm">{row.billing.email ?? "—"}</td>
                        <td class="text-right tabular-nums">{row.invoices}</td>
                        <td class="text-right whitespace-nowrap tabular-nums">
                            {#if row.account.balance.length === 0}
                                <span class="text-base-content/60">—</span>
                            {:else}
                                {balanceText(row.account)}
                            {/if}
                        </td>
                        <td class="whitespace-nowrap">
                            {#if row.account.overdue > 0}
                                <span
                                    class="badge badge-sm badge-error"
                                    data-testid="overdue-badge"
                                    title={row.account.oldest_overdue === null ? undefined : `The oldest was due ${row.account.oldest_overdue}`}
                                >
                                    {row.account.overdue} overdue
                                </span>
                            {:else}
                                <span class="text-base-content/60">—</span>
                            {/if}
                        </td>
                        <td class="whitespace-nowrap tabular-nums">{lastPaymentText(row.account)}</td>
                    </tr>
                {/each}
            </tbody>
        </table>
    </div>
{/if}
