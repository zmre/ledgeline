<script lang="ts">
    // From→to account chips: `source → dest` for simple two-sided txns,
    // degrading to a wrapped account list for N-way splits. Names that do not
    // fit are shortened by AccountLabel from the LEFT, which is the end nobody
    // reads — the full name stays in the hover tooltip (native title).
    //
    // Editing: with `onEdit`, each chip is a button that asks its row for a quick
    // edit of that account. While one is open (`edited`), the row's `field` takes
    // that chip's place; the other end of the flow stays beside it where there is
    // room, so it is plain which of the two is changing.
    //
    // In the register of one account (`registerOf`) only the others are chips,
    // after an arrow for which way the money went.
    //
    // Postings an `=` rule generated (`--auto`) are not chips: the
    // flow reads only the written postings, and a muted "+N auto" badge says
    // how many more the rules added. It links to the rule — the only place a
    // generated posting can be changed.
    import {openAutoRule} from "#lib/autoRules/openRule.js";
    import AccountLabel from "#lib/components/AccountLabel.svelte";
    import {chipMeasurer} from "#lib/components/textWidth.js";
    import type {Transaction} from "#lib/domain/types.js";
    import {rootPx} from "#ui/theme/scale.js";
    import {accountColumn} from "./accountColumn.svelte";
    import {flowChipRooms, othersChipRooms, splitChipRooms} from "./chipGeometry";
    import type {Snippet} from "svelte";
    import {type AccountFlow, accountFlow, generatedPostings, generatingRules, transferFlow, WAY_ARROW} from "./rowModel";

    let {
        txn,
        transferEnds,
        compact = false,
        onEdit,
        edited = null,
        field,
        registerOf = null,
    }: {
        txn: Transaction;
        /**
         * A journal card's account line: one line, never wrapping (the
         * card is a fixed height).
         */
        compact?: boolean;
        /**
         * A collapsed transfer row: the two real accounts, source
         * first. They render as this cell's ordinary flow chips, read-only — the
         * accounts live on two different transactions, so neither is this row's
         * to recategorize inline.
         */
        transferEnds?: readonly [string, string];
        /** An account was clicked, to be changed. Without it the chips are plain text. */
        onEdit?: (account: string) => void;
        /** The account being changed, whose place `field` takes. */
        edited?: string | null;
        field?: Snippet;
        /** The one account the list is a register of: left out, as it is on every row. */
        registerOf?: string | null;
    } = $props();

    /** Room the "+N auto" badge takes from the chips: its text at `badge-sm` plus the flex gap (60px at 100 %). */
    const AUTO_BADGE_REM = 3.75;
    const flow: AccountFlow = $derived(transferEnds === undefined ? accountFlow(txn, registerOf) : transferFlow(transferEnds, registerOf));
    const autoCount = $derived(transferEnds === undefined ? generatedPostings(txn).length : 0);
    const autoRules = $derived(generatingRules(txn));
    const autoTitle = $derived(
        `${autoCount} ${autoCount === 1 ? "posting" : "postings"} added by ${autoRules.map((rule) => `= ${rule.query}`).join(", ")} — open the rule`
    );

    // Room in px for each chip's text, or null when nothing has measured the
    // column (card layout, server render, first frame) — the labels then fall
    // back to their character budget. The chips are NOT width-capped in CSS any
    // more; these numbers only choose which string goes in, and flexbox still
    // does the laying out.
    //
    // Everything here is at the live root size, so a zoom re-derives it.
    const chipRooms = $derived.by(() => {
        const root = rootPx();
        const measure = chipMeasurer(root);
        // The "+N auto" badge takes its share of the cell before the chips do.
        const cell = accountColumn.width - (autoCount > 0 ? AUTO_BADGE_REM * root : 0);
        if (measure === null || cell <= 0) return null;
        if (flow.kind === "flow") return flowChipRooms([flow.source, flow.dest], cell, measure, root);
        if (flow.kind === "others") return othersChipRooms(flow.accounts, cell, flow.way !== null, root);
        return splitChipRooms(flow.accounts, cell, root);
    });
</script>

{#snippet autoBadge()}
    {#if autoCount > 0}
        <button
            type="button"
            class="badge shrink-0 cursor-pointer border-dashed badge-ghost badge-sm font-normal text-muted italic hover:badge-outline"
            title={autoTitle}
            aria-label={autoTitle}
            data-testid="auto-badge"
            onclick={() => void openAutoRule(autoRules[0]?.rule ?? 0)}
        >
            +{autoCount} auto
        </button>
    {/if}
{/snippet}

{#snippet chip(account: string, room: number | undefined)}
    {#if onEdit !== undefined}
        <button
            type="button"
            class="badge max-w-full min-w-0 cursor-pointer badge-ghost badge-sm hover:badge-outline"
            title="Edit category · {account}"
            onclick={() => onEdit(account)}
            data-quick-open
        >
            <AccountLabel name={account} title="Edit category · {account}" maxWidth={room} />
        </button>
    {:else}
        <span class="badge max-w-full min-w-0 badge-ghost badge-sm" title={account}><AccountLabel name={account} maxWidth={room} /></span>
    {/if}
{/snippet}

{#snippet otherEnd(account: string)}
    <span class="badge hidden max-w-2/5 min-w-0 badge-ghost badge-sm lg:inline-flex" title={account}><AccountLabel name={account} budget={18} /></span>
{/snippet}

{#snippet way()}
    {#if flow.kind === "others" && flow.way !== null}
        <span class="shrink-0 text-muted" aria-label={flow.way}>{WAY_ARROW[flow.way]}</span>
    {/if}
{/snippet}

{#snippet chips(accounts: readonly string[])}
    <!-- `max-w-full` rather than the old `max-w-44` (176px): this list wraps, so
         a chip too wide to share a line gets one to itself. Capping it at 176px
         inside a ~450px cell left the rest of that line blank for nothing. -->
    <div class={["flex min-w-0 gap-1", compact ? "flex-nowrap overflow-hidden" : "flex-wrap"]}>
        {#each accounts as account, index (account)}
            {@render chip(account, chipRooms?.[index])}
        {/each}
        {@render autoBadge()}
    </div>
{/snippet}

{#if edited !== null}
    <div class="flex min-w-0 items-center gap-1">
        {@render way()}
        {#if flow.kind === "flow" && edited === flow.dest}
            {@render otherEnd(flow.source)}
            <span class="hidden shrink-0 text-muted lg:inline" aria-label="to">&rarr;</span>
        {/if}
        {@render field?.()}
        {#if flow.kind === "flow" && edited === flow.source}
            <span class="hidden shrink-0 text-muted lg:inline" aria-label="to">&rarr;</span>
            {@render otherEnd(flow.dest)}
        {/if}
    </div>
{:else if flow.kind === "flow"}
    <div class="flex min-w-0 items-center gap-1">
        <!-- `min-w-0` and no narrower max-width: the two chips SHARE the cell by
             flex shrink instead of being capped at 45% each. A capped pair could
             not lend slack to one another, so a short source next to a long
             destination left the end of the column empty. -->
        {@render chip(flow.source, chipRooms?.[0])}
        <span class="shrink-0 text-muted" aria-label="to">&rarr;</span>
        {@render chip(flow.dest, chipRooms?.[1])}
        {@render autoBadge()}
    </div>
{:else if flow.kind === "others"}
    <div class="flex min-w-0 items-center gap-1">
        {@render way()}
        {@render chips(flow.accounts)}
    </div>
{:else}
    {@render chips(flow.accounts)}
{/if}
