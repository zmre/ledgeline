<script lang="ts">
    // One entry to tick. The whole row ticks it; the arrow at its end opens it.
    // One line from `md`, two on a phone, where the row is a target a thumb
    // can't miss. Off-screen rows aren't laid out (`content-visibility`), so an
    // account with thousands of old entries opened up still scrolls.

    import type {SessionRow} from "../types";

    let {
        row,
        ticked,
        day,
        amount,
        negative,
        running,
        others,
        cursor,
        canEdit,
        redateTo = null,
        onToggle,
        onOpen,
        onRedate,
    }: {
        row: SessionRow;
        ticked: boolean;
        day: string;
        /** As the statement prints it. */
        amount: string;
        negative: boolean;
        /** The balance after it, for a ticked row. */
        running: string | null;
        /** Where the money went or came from, shortened. */
        others: string;
        cursor: boolean;
        canEdit: boolean;
        /** The day to offer for an entry dated after the statement; null when it is not one, or can't be changed. */
        redateTo?: string | null;
        onToggle: () => void;
        onOpen: () => void;
        onRedate: () => void;
    } = $props();
</script>

<div
    class={[
        "group flex min-h-14 scroll-mt-(--reconcile-top) scroll-mb-24 items-stretch border-b border-base-300/70 [contain-intrinsic-size:auto_3.5rem] [content-visibility:auto] last:border-b-0 md:min-h-10 md:[contain-intrinsic-size:auto_2.5rem]",
        cursor ? "bg-primary/10 shadow-[inset_3px_0_0_0_var(--color-primary)]" : "hover:bg-base-200/60",
    ]}
    data-row={row.id}
    aria-current={cursor ? "true" : undefined}
>
    <label class="flex min-w-0 grow cursor-pointer items-center gap-3 py-1.5 pl-4">
        <input
            type="checkbox"
            class={["checkbox shrink-0 checkbox-sm", ticked && "checkbox-success"]}
            checked={ticked}
            tabindex={cursor ? 0 : -1}
            onchange={(event) => {
                // The store says what is ticked; the box follows it.
                event.currentTarget.checked = ticked;
                onToggle();
            }}
            aria-label="{row.description || 'No description'}, {day}, {amount}"
        />
        <span
            class="grid min-w-0 grow grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3 md:grid-cols-[6.5rem_minmax(0,1.4fr)_minmax(0,1fr)_7.5rem_7.5rem]"
            aria-hidden="true"
        >
            <span class="order-3 truncate text-xs text-muted tabular-nums md:order-none md:text-sm">
                {day}<span class="md:hidden">{row.code === "" ? "" : ` · #${row.code}`}{others === "" ? "" : ` · ${others}`}</span>
            </span>
            <span class={["order-1 truncate md:order-none md:text-sm", ticked ? "text-base-content" : "text-base-content/90"]} title={row.description}>
                {row.description || "(no description)"}{#if row.code !== ""}<span class="ml-2 text-xs text-muted max-md:hidden">#{row.code}</span>{/if}
                {#if row.fromBank}<span class="ml-2 text-xs text-muted max-md:hidden" title="This entry came from your bank">from bank</span>{/if}
            </span>
            <span class="hidden truncate text-sm text-muted md:block" title={row.others.join(", ")}>{others}</span>
            <span class={["order-2 text-right font-mono tabular-nums md:order-none md:text-sm", negative && "text-error-text"]}>{amount}</span>
            <span class="order-4 text-right font-mono text-xs text-muted tabular-nums md:order-none md:text-sm" data-testid="row-running">{running ?? ""}</span>
        </span>
    </label>
    {#if redateTo !== null}
        <button
            type="button"
            class="btn self-center btn-ghost btn-xs"
            tabindex={cursor ? 0 : -1}
            title="It is on the statement: change its date (d)"
            onclick={onRedate}
        >
            Date it {redateTo}
        </button>
    {/if}
    <button
        type="button"
        class="flex w-11 shrink-0 cursor-pointer items-center justify-center text-muted opacity-60 hover:text-base-content hover:opacity-100 focus-visible:opacity-100"
        aria-label="{canEdit ? 'Edit' : 'Show'} {row.description || 'this entry'}"
        title={canEdit ? "Edit (Enter)" : "Show in the journal"}
        tabindex={cursor ? 0 : -1}
        onclick={onOpen}
    >
        <svg viewBox="0 0 24 24" class="size-4" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
            <path d="m9 6 6 6-6 6" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
    </button>
</div>
