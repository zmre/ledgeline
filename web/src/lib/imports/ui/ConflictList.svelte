<script lang="ts">
    // The rows an import found already in the journal, held differently: one
    // block per row, a Field | In your journal | In the export grid with the
    // words that differ highlighted, "Show whole transactions" to see both
    // sides in full, and Open in journal to edit the journal's copy.
    //
    // With `choices` (the whole-book import) each row also gets
    // Keep mine / Use the export's, which rides on the Import; "Keep mine" is
    // every row's default. Without it (the CSV dry run) the list only shows.
    //
    // A row's `index` is only good for the journal generation the list was
    // built against, so Open in journal reads the transaction first and checks
    // it still carries the row's id before opening it.
    import {untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {decodeRow} from "#lib/api/journalViewDecode.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import TxnDetails from "#lib/accrual/ui/TxnDetails.svelte";
    import {txnDetails} from "#lib/accrual/details.svelte.js";
    import type {Transaction} from "#lib/domain/types.js";
    import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
    import TxnDetailBody from "#lib/journal/TxnDetailBody.svelte";
    import ReviewIcon from "#lib/review/ui/ReviewIcon.svelte";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {
        carriesId,
        choiceSummary,
        conflictDateTitle,
        conflictHeading,
        conflictListTitle,
        diffSegments,
        fieldLabel,
        notUpdatableReason,
        type ConflictChoices,
        type Segment,
    } from "../conflictModel";
    import type {Conflict, QbConflict} from "../importTypes";

    let {
        conflicts,
        total,
        incomingLabel = "In the export",
        incomingTxn,
        onShowWhole,
        choices = null,
        onStale,
        testid = "conflict-list",
    }: {
        conflicts: readonly (Conflict | QbConflict)[];
        /** How many there are; `conflicts` may be capped by the engine. */
        total: number;
        /** The third column's heading. */
        incomingLabel?: string;
        /** The import's own version of row `id`, for Show whole transactions; absent or null shows the journal's side only. */
        incomingTxn?: (id: string) => Transaction | null;
        /** The whole transactions of these rows are on screen: read what `incomingTxn` needs. */
        onShowWhole?: (ids: readonly string[]) => void;
        choices?: ConflictChoices | null;
        /** The list named a journal transaction that has since moved: re-read whatever built it. */
        onStale?: () => void;
        testid?: string;
    } = $props();

    const today = localToday();
    let showWhole = $state(false);
    let opening = $state<string | null>(null);
    let notice = $state<{id: string; text: string} | null>(null);

    const qbConflicts = $derived(conflicts.filter((conflict): conflict is QbConflict => "updatable" in conflict));
    const anyUpdatable = $derived(qbConflicts.some((conflict) => conflict.updatable));

    // Again for each new list, which a re-read of the preview brings.
    $effect(() => {
        if (!showWhole) return;
        const ids = conflicts.map((conflict) => conflict.id);
        untrack(() => onShowWhole?.(ids));
    });

    async function openInJournal(conflict: Conflict): Promise<void> {
        const serverUrl = settings.serverUrl;
        if (conflict.index === null || serverUrl === null) return;
        const index = conflict.index;
        opening = conflict.id;
        notice = null;
        try {
            const row = decodeRow(await new LedgelineApi(serverUrl).transaction(index, localToday()), `transaction ${index}`);
            if (!carriesId(row.txn, conflict.id)) {
                notice = {
                    id: conflict.id,
                    text:
                        onStale === undefined
                            ? "Your journal changed since this list was made. Run the preview again to refresh it."
                            : "Your journal changed since this list was made. Reading it again; try once it updates.",
                };
                onStale?.();
                return;
            }
            txnModal.openEdit(index);
            await goto(resolve("/"));
        } catch (cause) {
            notice = {id: conflict.id, text: `Couldn't open it: ${cause instanceof Error ? cause.message : String(cause)}`};
        } finally {
            opening = null;
        }
    }

    /** The journal side of Show whole transactions has moved on to another transaction. */
    function movedOn(conflict: Conflict): boolean {
        if (conflict.index === null) return false;
        const detail = txnDetails.get(conflict.index);
        return detail !== null && detail.state === "ready" && !carriesId(detail.txn, conflict.id);
    }
</script>

{#snippet cell(segments: Segment[], testid: string)}
    <td class="px-2 py-1 align-top font-mono text-xs [overflow-wrap:anywhere]" data-testid={testid}>
        {#if segments.length === 0}<span class="text-muted">(blank)</span>{/if}
        {#each segments as part, i (i)}
            {#if part.changed}<mark class="rounded-sm bg-warning/30 px-0.5 text-inherit" data-testid="conflict-changed">
                    {part.text}
                </mark>{:else}{part.text}{/if}
        {/each}
    </td>
{/snippet}

<section class="flex flex-col gap-2" aria-label="Rows your journal holds differently" data-testid={testid}>
    <div class="flex flex-wrap items-center gap-2">
        <h3 class="text-sm font-semibold tracking-tight" data-testid="conflict-list-title">{conflictListTitle(conflicts.length, total)}</h3>
        <button
            type="button"
            class="btn ml-auto btn-ghost btn-xs"
            aria-pressed={showWhole}
            onclick={() => (showWhole = !showWhole)}
            data-testid="conflict-show-whole"
        >
            {showWhole ? "Hide whole transactions" : "Show whole transactions"}
        </button>
    </div>
    {#if choices !== null && anyUpdatable}
        <div class="flex flex-wrap items-center gap-2 text-sm">
            <span class="text-muted" role="status" data-testid="conflict-choice-summary">{choiceSummary(qbConflicts, (id) => choices.isUpdating(id))}</span>
            <span class="ml-auto flex gap-1">
                <button type="button" class="btn btn-xs" disabled={choices.disabled} onclick={() => choices.setAll(false)} data-testid="conflict-keep-all">
                    Keep all mine
                </button>
                <button type="button" class="btn btn-xs" disabled={choices.disabled} onclick={() => choices.setAll(true)} data-testid="conflict-use-all">
                    Use all the export's
                </button>
            </span>
        </div>
    {/if}

    <ul class="flex flex-col gap-2">
        {#each conflicts as conflict (conflict.id)}
            {@const heading = conflictHeading(conflict, today)}
            {@const qb = "updatable" in conflict ? conflict : null}
            <li class="flex flex-col gap-2 rounded-box border border-base-content/10 p-2" data-testid="conflict-row" data-id={conflict.id}>
                <div class="flex flex-wrap items-center gap-2 text-sm">
                    <span class="badge badge-ghost font-mono badge-sm" title="Import id">{conflict.id}</span>
                    {#if heading !== ""}
                        <span class="min-w-0 grow truncate font-medium" title={conflictDateTitle(conflict)}>{heading}</span>
                    {:else}
                        <span class="grow"></span>
                    {/if}
                    {#if conflict.index !== null}
                        <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            disabled={opening !== null}
                            onclick={() => void openInJournal(conflict)}
                            data-testid="conflict-open"
                        >
                            {#if opening === conflict.id}<span class="loading loading-xs loading-spinner"></span>{:else}<ReviewIcon
                                    name="pencil"
                                    class="h-3.5 w-3.5"
                                />{/if}
                            Open in journal
                        </button>
                    {/if}
                </div>
                {#if notice !== null && notice.id === conflict.id}
                    <p class="text-xs text-warning" role="status" data-testid="conflict-notice">{notice.text}</p>
                {/if}

                <div class="overflow-x-auto">
                    <table class="w-full table-fixed border-collapse text-left">
                        <thead>
                            <tr class="text-xs text-muted">
                                <th class="w-1/5 px-2 py-1 font-normal">Field</th>
                                <th class="px-2 py-1 font-normal">In your journal</th>
                                <th class="px-2 py-1 font-normal">{incomingLabel}</th>
                            </tr>
                        </thead>
                        <tbody>
                            {#each conflict.diffs as diff, i (`${diff.field}:${i}`)}
                                {@const parts = diffSegments(diff.existing, diff.incoming)}
                                <tr class="border-t border-base-content/5" data-testid="conflict-diff">
                                    <th scope="row" class="px-2 py-1 align-top text-xs font-normal">{fieldLabel(diff.field)}</th>
                                    {@render cell(parts.existing, "conflict-existing")}
                                    {@render cell(parts.incoming, "conflict-incoming")}
                                </tr>
                            {/each}
                        </tbody>
                    </table>
                </div>

                {#if qb !== null && choices !== null}
                    <div class="flex flex-wrap items-center gap-3 text-sm" role="radiogroup" aria-label={`Which version of ${conflict.id} to keep`}>
                        <label class="flex items-center gap-1.5">
                            <input
                                type="radio"
                                class="radio radio-xs"
                                name={`conflict-choice-${conflict.id}`}
                                checked={!choices.isUpdating(conflict.id)}
                                disabled={choices.disabled || !qb.updatable}
                                onchange={() => choices.set(conflict.id, false)}
                                data-testid="conflict-keep"
                            />
                            Keep mine
                        </label>
                        <label class="flex items-center gap-1.5">
                            <input
                                type="radio"
                                class="radio radio-xs"
                                name={`conflict-choice-${conflict.id}`}
                                checked={choices.isUpdating(conflict.id)}
                                disabled={choices.disabled || !qb.updatable}
                                onchange={() => choices.set(conflict.id, true)}
                                data-testid="conflict-use"
                            />
                            Use the export's
                        </label>
                        {#if notUpdatableReason(qb) !== null}
                            <span class="text-xs text-muted" data-testid="conflict-not-updatable">{notUpdatableReason(qb)}</span>
                        {/if}
                    </div>
                {/if}

                {#if showWhole}
                    {@const incoming = incomingTxn?.(conflict.id) ?? null}
                    <div class="grid gap-2 {incoming === null ? '' : 'md:grid-cols-2'}" data-testid="conflict-whole">
                        <div class="min-w-0">
                            <p class="text-xs text-muted">In your journal</p>
                            {#if conflict.index !== null}
                                <TxnDetails index={conflict.index} />
                                {#if movedOn(conflict)}
                                    <p class="mt-1 text-xs text-warning" role="status">
                                        This is no longer the transaction with this id; your journal changed since the list was made.
                                    </p>
                                {/if}
                            {:else}
                                <p class="text-sm text-muted">Not available from this engine.</p>
                            {/if}
                        </div>
                        {#if incoming !== null}
                            <div class="min-w-0">
                                <p class="text-xs text-muted">{incomingLabel}</p>
                                <div class="mt-2 min-w-0 rounded-box border border-base-content/10 bg-base-200/40 p-3" data-testid="conflict-incoming-txn">
                                    <TxnDetailBody txn={incoming} compact />
                                </div>
                            </div>
                        {/if}
                    </div>
                {/if}
            </li>
        {/each}
    </ul>
</section>
