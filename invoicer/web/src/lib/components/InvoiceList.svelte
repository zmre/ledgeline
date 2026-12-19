<!-- The invoice list, read-only: `GET /api/invoices` as
     the server filters and sorts it. With `onSort`, the headers sort
     (SortHeader: a button each, `aria-sort` on the `<th>`); overdue rows are
     tinted, not only their badge. With `filtered`, an empty list says nothing
     matches and offers Clear filters, instead of the first-invoice card.

     A click anywhere on a row opens its invoice (Patrick, 2026-11-23), except
     on a link or button inside it, which do their own thing. The row itself
     isn't made a link (a row can't wrap the number's link without nesting
     interactive elements): the number is the row's one link, so the keyboard
     reaches each invoice with Tab and opens it with Enter, and a screen reader
     reads one link per row. The row click is the pointer's shortcut to it.

     Keyboard: `j`/`k` move a row cursor (a ring, the row's link
     focused), Enter or `o` opens it, `g g`/`G` jump to the ends, Escape drops
     it; with `onSort`, `s` sorts by the next column and `S` flips the order.

     `cards` (the page's call: a touch-only device below `md`)
     shows two-line cards instead of the table, which would otherwise
     scroll sideways on a phone and so couldn't be swiped. With `onStep` each
     card swipes (#lib/rowSwipes.ts picks the actions by status): right for
     its next step, left for Edit and the rest, a long press to edit. The
     number stays the card's one link and a tap opens it, as a row. The
     column sort is the table's headers' (and `s`/`S`); the cards keep the
     order the URL asks for. -->
<script lang="ts">
    import SwipeCard from "#ui/components/swipe/SwipeCard.svelte";
    import {kindLabel, type InvoiceEntry} from "#lib/invoices.js";
    import type {ListCursor} from "#ui/ui/listCursor.svelte.js";
    import {CURSOR_ROW, rowKeys} from "#lib/keys/rowKeys.svelte.js";
    import {sortKeys} from "#lib/keys/sortKeys.js";
    import {editorBinding} from "#lib/externalEditor.svelte.js";
    import type {SortDir} from "#lib/listQuery.js";
    import {rowClick} from "#lib/rows.js";
    import {invoiceSwipe, swipeActions, type InvoiceStep} from "#lib/rowSwipes.js";
    import EmptyState from "./EmptyState.svelte";
    import SortHeader from "./SortHeader.svelte";
    import StatusBadge from "./StatusBadge.svelte";

    let {
        invoices,
        href,
        onOpen,
        newHref = "new",
        shown = {sort: "date", dir: "desc"},
        onSort,
        filtered = false,
        onClear,
        cards = false,
        onStep,
    }: {
        invoices: InvoiceEntry[];
        href: (doc: InvoiceEntry) => string;
        onOpen?: (doc: InvoiceEntry) => void;
        newHref?: string;
        /** The column the rows are sorted by (the server's order is Date, newest first). */
        shown?: {sort: string; dir: SortDir};
        /** Sort by a column; without it the headers are plain text. */
        onSort?: (column: string) => void;
        /** A filter narrows the list: empty means "nothing matches", not "no invoices yet". */
        filtered?: boolean;
        onClear?: () => void;
        /** Cards instead of the table (touch, narrow). */
        cards?: boolean;
        /** A card's swipe chose `step` for `doc`; without it the cards don't swipe. */
        onStep?: (doc: InvoiceEntry, step: InvoiceStep) => void;
    } = $props();

    const COLUMNS: {column: string; label: string; align?: "right"}[] = [
        {column: "number", label: "Number"},
        {column: "customer", label: "Customer"},
        {column: "date", label: "Date"},
        {column: "due", label: "Due"},
        {column: "total", label: "Total", align: "right"},
        {column: "status", label: "Status"},
    ];

    let tableEl = $state<HTMLTableElement | null>(null);
    let cardsEl = $state<HTMLUListElement | null>(null);
    const cursor: ListCursor<InvoiceEntry> = rowKeys<InvoiceEntry>({
        id: "invoice-list",
        group: "Invoices",
        noun: "invoice",
        items: () => invoices,
        keyOf: (doc) => doc.path,
        root: () => (cards ? cardsEl : tableEl),
        open: () => onOpen,
        extra: [
            ...sortKeys({
                group: "Invoices",
                columns: COLUMNS.map((c) => c.column),
                shown: () => shown,
                onSort: () => onSort,
            }),
            editorBinding("Invoices", () => (cursor.item === null ? null : {path: cursor.item.path})),
        ],
    });
</script>

{#if invoices.length === 0 && filtered}
    <div class="rounded-box border border-base-300 px-4 py-8 text-center" data-testid="invoice-list-no-match">
        <p class="text-base-content/70">No invoices match these filters.</p>
        {#if onClear !== undefined}
            <button type="button" class="btn mt-3 btn-outline btn-sm" onclick={onClear} data-testid="invoice-list-clear">Clear filters</button>
        {/if}
    </div>
{:else if invoices.length === 0}
    <EmptyState
        title="No invoices yet"
        text="Invoices you write here are drafts until you send them; sending books them in your journal."
        action="New invoice"
        href={newHref}
        testid="invoice-list-empty"
        actionTestid="invoice-list-new"
    />
{:else if cards}
    <ul class="flex flex-col gap-2" bind:this={cardsEl} aria-label="Invoices" data-testid="invoice-cards">
        {#each invoices as doc, at (doc.path)}
            {@const kind = kindLabel(doc.doc_type)}
            {@const swipe = swipeActions(invoiceSwipe(doc), (step) => onStep?.(doc, step), "invoice-swipe")}
            <li data-cursor={cursor.index === at ? "" : undefined} data-testid="invoice-card" data-number={doc.number}>
                <SwipeCard id={doc.path} enabled={onStep !== undefined} leading={swipe.leading} trailing={swipe.trailing} onLongPress={swipe.onLongPress}>
                    <!-- The pointer's shortcut, as a row's; the number's link is the keyboard's and VoiceOver's way in. -->
                    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                    <div
                        class="flex cursor-pointer flex-col gap-1 rounded-box px-3 py-2 {doc.overdue ? 'bg-error/10' : 'bg-base-200'} {cursor.index === at
                            ? CURSOR_ROW
                            : ''}"
                        data-overdue={doc.overdue ? "true" : undefined}
                        onclick={(event) => rowClick(event, onOpen === undefined ? undefined : () => onOpen(doc))}
                    >
                        <div class="flex min-w-0 items-baseline gap-2">
                            <span class="shrink-0 font-medium whitespace-nowrap">
                                <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the page passes `href` built with resolve() -->
                                <a class="link link-hover" href={href(doc)} data-row-link>{doc.number ?? doc.title}</a>
                                {#if kind !== null}<span class="ml-1 text-xs text-base-content/60">{kind}</span>{/if}
                            </span>
                            <span class="min-w-0 truncate">{doc.invoicee.name ?? "—"}</span>
                            <span class="ml-auto shrink-0 font-medium whitespace-nowrap tabular-nums">{doc.total ?? "—"}</span>
                        </div>
                        <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-base-content/70">
                            <span class="whitespace-nowrap tabular-nums">{doc.date ?? "—"}</span>
                            {#if doc.due_date !== null}
                                <span class="whitespace-nowrap tabular-nums {doc.overdue ? 'font-medium text-error-text' : ''}">due {doc.due_date}</span>
                            {/if}
                            <span class="ml-auto flex items-center gap-1">
                                <StatusBadge {doc} />
                                {#if doc.problems.errors > 0}
                                    <span class="badge badge-outline badge-xs badge-error">
                                        {doc.problems.errors}
                                        {doc.problems.errors === 1 ? "error" : "errors"}
                                    </span>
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
        <table class="table table-sm" bind:this={tableEl} data-testid="invoice-list">
            <thead>
                <tr>
                    {#each COLUMNS as c (c.column)}
                        {#if onSort !== undefined}
                            <SortHeader column={c.column} label={c.label} {shown} {onSort} align={c.align} />
                        {:else}
                            <th class={c.align === "right" ? "text-right" : ""}>{c.label}</th>
                        {/if}
                    {/each}
                </tr>
            </thead>
            <tbody>
                {#each invoices as doc, at (doc.path)}
                    {@const kind = kindLabel(doc.doc_type)}
                    <!-- The pointer's shortcut; the number's link is the keyboard's way in (see the top). -->
                    <tr
                        class="cursor-pointer {doc.overdue ? 'bg-error/8 hover:bg-error/15' : 'hover:bg-base-200'} {cursor.index === at ? CURSOR_ROW : ''}"
                        data-cursor={cursor.index === at ? "" : undefined}
                        data-testid="invoice-row"
                        data-number={doc.number}
                        data-overdue={doc.overdue ? "true" : undefined}
                        onclick={(event) => rowClick(event, onOpen === undefined ? undefined : () => onOpen(doc))}
                    >
                        <td class="font-medium whitespace-nowrap">
                            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the page passes `href` built with resolve() -->
                            <a class="link link-hover" href={href(doc)} data-row-link>{doc.number ?? doc.title}</a>
                            {#if kind !== null}<span class="ml-1 text-xs text-base-content/60">{kind}</span>{/if}
                        </td>
                        <td>{doc.invoicee.name ?? "—"}</td>
                        <td class="whitespace-nowrap tabular-nums">{doc.date ?? "—"}</td>
                        <td class="whitespace-nowrap tabular-nums {doc.overdue ? 'font-medium text-error-text' : ''}">{doc.due_date ?? "—"}</td>
                        <td class="text-right whitespace-nowrap tabular-nums">{doc.total ?? "—"}</td>
                        <td>
                            <StatusBadge {doc} />
                            {#if doc.problems.errors > 0}
                                <span class="ml-1 badge badge-outline badge-xs badge-error" title="ledgeline-invoicer check lists them">
                                    {doc.problems.errors}
                                    {doc.problems.errors === 1 ? "error" : "errors"}
                                </span>
                            {/if}
                        </td>
                    </tr>
                {/each}
            </tbody>
        </table>
    </div>
{/if}
