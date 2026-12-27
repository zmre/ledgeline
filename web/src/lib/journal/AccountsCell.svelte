<script lang="ts">
    // From→to account chips: `source → dest` for simple two-sided txns,
    // degrading to a wrapped account list for N-way splits. Names that do not
    // fit are shortened by AccountLabel from the LEFT, which is the end nobody
    // reads — the full name stays in the hover tooltip (native title).
    //
    // Editing: when the native engine is connected (editing.canEdit), each chip
    // is a button; clicking it swaps the cell for an autocomplete input that
    // recategorizes EVERY posting on that account (usually one) via a surgical
    // PATCH {postings:[{index, account}]}. Enter/blur commits, Escape cancels.
    //
    // Postings an `=` rule generated (`--auto`) are not chips: the
    // flow reads only the written postings, and a muted "+N auto" badge says
    // how many more the rules added. It links to the rule — the only place a
    // generated posting can be changed.
    import {accountPatch} from "#lib/api/editMapping.js";
    import {openAutoRule} from "#lib/autoRules/openRule.js";
    import AccountLabel from "#lib/components/AccountLabel.svelte";
    import {chipMeasurer} from "#lib/components/textWidth.js";
    import type {Transaction} from "#lib/domain/types.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {rootPx} from "#ui/theme/scale.js";
    import {accountColumn} from "./accountColumn.svelte";
    import {flowChipRooms, splitChipRooms} from "./chipGeometry";
    import AccountInput from "#ui/components/AccountInput.svelte";
    import {untrack} from "svelte";
    import {rowActions} from "./rowAction.svelte";
    import {ENTRY_MOVED, sameEntry} from "./sameEntry";
    import {type AccountFlow, accountFlow, generatedPostings, generatingRules} from "./rowModel";

    let {
        txn,
        transferEnds,
        compact = false,
    }: {
        txn: Transaction;
        /**
         * A journal card's account line: one line, never wrapping (the
         * card is a fixed height), and read-only, since a tap on a card opens the
         * whole transaction rather than an inline field too small to type in.
         */
        compact?: boolean;
        /**
         * A collapsed transfer row: the two real accounts, source
         * first. They render as this cell's ordinary flow chips, read-only — the
         * accounts live on two different transactions, so neither is this row's
         * to recategorize inline.
         */
        transferEnds?: readonly [string, string];
    } = $props();

    /** Room the "+N auto" badge takes from the chips: its text at `badge-sm` plus the flex gap (60px at 100 %). */
    const AUTO_BADGE_REM = 3.75;
    const flow: AccountFlow = $derived(transferEnds === undefined ? accountFlow(txn) : {kind: "flow", source: transferEnds[0], dest: transferEnds[1]});
    const autoCount = $derived(transferEnds === undefined ? generatedPostings(txn).length : 0);
    const autoRules = $derived(generatingRules(txn));
    const autoTitle = $derived(
        `${autoCount} ${autoCount === 1 ? "posting" : "postings"} added by ${autoRules.map((rule) => `= ${rule.query}`).join(", ")} — open the rule`
    );
    const canEdit = $derived(editing.canEdit && transferEnds === undefined && !compact && txn.csv === undefined);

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
        return splitChipRooms(flow.accounts, cell, root);
    });

    // The account currently being edited (null = not editing), plus its draft value.
    let editingAccount = $state<string | null>(null);
    let draft = $state("");
    /** The transaction the open field was opened on. */
    let draftOf: Transaction | null = null;

    // A refresh can put another transaction under this row; the draft is not its.
    $effect(() => {
        const now = txn;
        untrack(() => {
            if (editingAccount === null || draftOf === null || sameEntry(draftOf, now)) return;
            editingAccount = null;
            editing.reportFailure({kind: "conflict", message: ENTRY_MOVED});
        });
    });

    function startEdit(account: string): void {
        if (!canEdit) return;
        editingAccount = account;
        draftOf = txn;
        draft = account;
    }

    async function commit(): Promise<void> {
        const previous = editingAccount;
        if (previous === null) return;
        const next = draft.trim();
        editingAccount = null;
        if (next === "" || next === previous) return;
        const patch = accountPatch(txn, previous, next);
        if (patch.postings === undefined || patch.postings.length === 0) return;
        const result = await editing.patch(txn.index, patch);
        if (!result.ok && result.failure.kind !== "conflict") editing.reportFailure(result.failure);
    }

    function cancel(): void {
        editingAccount = null;
    }

    // Answer `c` from the keyboard. This cell owns `startEdit`, so it consumes
    // the request directly rather than routing it through TransactionRow.
    //
    // Targets the flow's DESTINATION — the category you actually recategorize —
    // falling back to the first account of an N-way split.
    $effect(() => {
        const request = rowActions.request;
        if (request === null || request.txnIndex !== txn.index || request.action !== "category") return;
        rowActions.consume(request.nonce);
        startEdit(flow.kind === "flow" ? flow.dest : (flow.accounts[0] ?? ""));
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

{#if editingAccount !== null}
    <AccountInput bind:value={draft} accountNames={journal.openAccountNames} size="xs" autofocus onCommit={commit} onCancel={cancel} />
{:else if flow.kind === "flow"}
    <div class="flex min-w-0 items-center gap-1">
        <!-- `min-w-0` and no max-width: the two chips SHARE the cell by flex
             shrink instead of being capped at 45% each. A capped pair could not
             lend slack to one another, so a short source next to a long
             destination left the end of the column empty. -->
        {#if canEdit}
            <button
                type="button"
                class="badge min-w-0 cursor-pointer badge-ghost badge-sm hover:badge-outline"
                title="Edit category · {flow.source}"
                onclick={() => startEdit(flow.source)}
            >
                <AccountLabel name={flow.source} title="Edit category · {flow.source}" maxWidth={chipRooms?.[0]} />
            </button>
            <span class="shrink-0 text-muted" aria-label="to">&rarr;</span>
            <button
                type="button"
                class="badge min-w-0 cursor-pointer badge-ghost badge-sm hover:badge-outline"
                title="Edit category · {flow.dest}"
                onclick={() => startEdit(flow.dest)}
            >
                <AccountLabel name={flow.dest} title="Edit category · {flow.dest}" maxWidth={chipRooms?.[1]} />
            </button>
        {:else}
            <span class="badge min-w-0 badge-ghost badge-sm" title={flow.source}><AccountLabel name={flow.source} maxWidth={chipRooms?.[0]} /></span>
            <span class="shrink-0 text-muted" aria-label="to">&rarr;</span>
            <span class="badge min-w-0 badge-ghost badge-sm" title={flow.dest}><AccountLabel name={flow.dest} maxWidth={chipRooms?.[1]} /></span>
        {/if}
        {@render autoBadge()}
    </div>
{:else}
    <!-- `max-w-full` rather than the old `max-w-44` (176px): this list wraps, so
         a chip too wide to share a line gets one to itself. Capping it at 176px
         inside a ~450px cell left the rest of that line blank for nothing. -->
    <div class={["flex min-w-0 gap-1", compact ? "flex-nowrap overflow-hidden" : "flex-wrap"]}>
        {#each flow.accounts as account, index (account)}
            {#if canEdit}
                <button
                    type="button"
                    class="badge max-w-full min-w-0 cursor-pointer badge-ghost badge-sm hover:badge-outline"
                    title="Edit category · {account}"
                    onclick={() => startEdit(account)}
                >
                    <AccountLabel name={account} title="Edit category · {account}" maxWidth={chipRooms?.[index]} />
                </button>
            {:else}
                <span class="badge max-w-full min-w-0 badge-ghost badge-sm" title={account}><AccountLabel name={account} maxWidth={chipRooms?.[index]} /></span>
            {/if}
        {/each}
        {@render autoBadge()}
    </div>
{/if}
