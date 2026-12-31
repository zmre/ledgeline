<!-- One account in the Balances list: name over "As of", amount right-aligned on
     the first line. Two lines rather than a table because the amounts are the
     scan target and a table would put the dates in a column competing for that
     attention.

     # Why this is its own component

     Only so each row can MEASURE its own name cell. The insights box is far
     wider than the journal's accounts column, and `AccountLabel`'s unmeasured
     fallback is a thirty-character budget tuned for that column — so
     `liabilities:creditcards:chase-sapphire` came out as
     `lia:creditcards:chase-sapphire` in a panel with several hundred spare
     pixels. Measuring hands the label the room it actually has, and it only
     abbreviates once that room runs out (see AccountLabel's own notes).

     Rows differ from one another here — `justify-between` gives the name cell
     whatever the amount beside it did not take, and amounts are different
     widths — so this genuinely is per-row and not one number for the list. The
     cost is bounded: this list is short and does not virtualize, unlike the
     journal table, which is why THAT one shares a single observer on its
     column header (`journal/accountColumn.svelte.ts`).

     This cannot oscillate. The name cell is `flex-1 min-w-0`, i.e.
     `flex-basis: 0%`, so its width comes from the container and the amount
     beside it and never from its own content — a longer label cannot widen the
     box that decided how long the label may be.

     The row is a button: click or Enter filters the journal to the
     account AND pins its running balance, keeping the date range. The pinned
     account's row is highlighted, so the row you clicked is
     visibly the one the line beside the list charts. -->
<script lang="ts">
    import AccountLabel from "#lib/components/AccountLabel.svelte";
    import type {BalanceRow} from "#lib/journalView/types.js";

    let {
        entry,
        formatted,
        overdrawn,
        dotColor,
        pinned = false,
        reconcile,
        onOpen,
    }: {
        entry: BalanceRow;
        /** The already-formatted amount; formatting needs the commodity and style the list owns. */
        formatted: string;
        /** Shown below zero where that is wrong: in the Cash list, never among the liabilities, where it is normal. */
        overdrawn: boolean;
        /** Pie-slice colour for this account, when it has one. */
        dotColor?: string;
        /** This is the pinned account, whose line the chart beside the list draws. */
        pinned?: boolean;
        /** Where to check this account against its statement. */
        reconcile: string;
        /** Show this account in the journal with its running balance pinned. */
        onOpen: () => void;
    } = $props();

    /** The name renders at `text-sm` (0.875rem); the measurer has to be told, or it answers for the chip's 0.75rem. */
    const NAME_FONT_SIZE_REM = 0.875;

    /**
     * Coarse fallback for the frame before the observer reports, and for engines
     * without one (jsdom, server rendering). Wider than `ACCOUNT_LABEL_BUDGET`
     * because this panel is wider than the column that number was tuned for;
     * where it overshoots, CSS clips from the left and the leaf still survives.
     */
    const FALLBACK_BUDGET = 44;

    let nameWidth = $state(0);

    /** Publish this row's name-cell content width. Same shape, and same guards, as `measureAccountColumn`. */
    function measureName(node: HTMLElement): {destroy(): void} | undefined {
        if (typeof ResizeObserver === "undefined") return undefined;
        const observer = new ResizeObserver((entries) => {
            const width = entries[0]?.contentRect?.width;
            if (typeof width !== "number" || !Number.isFinite(width) || width <= 0) return;
            // Sub-pixel noise would re-render the label for no visible change.
            if (Math.abs(width - nameWidth) < 1) return;
            nameWidth = width;
        });
        try {
            observer.observe(node);
        } catch {
            // An engine with the constructor that rejects the target falls back
            // to characters rather than taking the panel down.
            return undefined;
        }
        return {
            destroy(): void {
                observer.disconnect();
            },
        };
    }
</script>

<li class="flex items-center gap-1">
    <button
        type="button"
        class={[
            "flex min-w-0 flex-1 cursor-pointer items-baseline justify-between gap-3 rounded px-1 py-1 text-left hover:bg-base-300/60 focus-visible:bg-primary/25 focus-visible:outline-none",
            pinned && "bg-primary/15",
        ]}
        title="Show {entry.account} in the journal with its running balance"
        aria-current={pinned ? "true" : undefined}
        onclick={onOpen}
        data-account={entry.account}
    >
        <span class="flex min-w-0 flex-1 flex-col">
            <span class="flex min-w-0 items-baseline gap-1.5">
                {#if dotColor !== undefined}
                    <span class="inline-block h-2 w-2 shrink-0 rounded-full" style="background:{dotColor}"></span>
                {/if}
                <span class="min-w-0 flex-1 text-sm" use:measureName>
                    <AccountLabel
                        name={entry.account}
                        maxWidth={nameWidth > 0 ? nameWidth : undefined}
                        fontSizeRem={NAME_FONT_SIZE_REM}
                        budget={FALLBACK_BUDGET}
                    />
                </span>
            </span>
            <span class="text-xs text-muted">
                {#if entry.asOf === null}
                    No activity
                {:else}
                    <!-- `&nbsp;` and not a plain space: Svelte trims whitespace at an element
                     boundary, so a leading " · " written inside the span rendered as
                     "2026-04-05· checked", with the space eaten. -->
                    As of {entry.asOf}{#if entry.confirmed}<span title="Confirmed by a balance assertion in the journal">&nbsp;· checked</span>{/if}
                {/if}
            </span>
        </span>
        <span class="shrink-0 font-mono text-sm tabular-nums {overdrawn ? 'font-semibold text-error-text' : ''}">{formatted}</span>
    </button>
    <!-- eslint-disable svelte/no-navigation-without-resolve -- the caller's href is resolved -->
    <a
        class="btn btn-square shrink-0 btn-ghost text-muted btn-xs hover:text-base-content pointer-coarse:btn-sm"
        href={reconcile}
        aria-label="Reconcile {entry.account}"
        title="Reconcile with its statement"
        data-testid="balance-reconcile"
    >
        <svg viewBox="0 0 24 24" class="size-4" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
            <circle cx="12" cy="12" r="9" /><path d="m8 12.5 2.7 2.7L16 9.5" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
    </a>
    <!-- eslint-enable svelte/no-navigation-without-resolve -->
</li>
