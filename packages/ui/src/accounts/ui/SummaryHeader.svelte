<!-- What the account IS, before any field: its type and where that comes
     from, its tracker kind, how much it is used, where it is declared, and
     one figure with a twelve-month sparkline. -->
<script lang="ts">
    import {MAIN_OF, TRACK_KINDS, TYPE_LABELS, type EffectiveType, type TrackerKind} from "../model";
    import type {AccountEntry, AccountInfo} from "../types";
    import Spark from "./Spark.svelte";

    let {
        name,
        display,
        type,
        tracker,
        entry,
        info,
        closed,
        onOpenFile,
    }: {
        name: string;
        /** The Display name, own or unsaved, or "". */
        display: string;
        type: EffectiveType;
        tracker: TrackerKind | null;
        entry: AccountEntry | null;
        info: AccountInfo | null;
        /** The effective closed date, or null. */
        closed: string | null;
        onOpenFile: (() => void) | null;
    } = $props();

    const cut = $derived(name.lastIndexOf(":"));
    const kindLabel = $derived(tracker === null ? "" : (TRACK_KINDS.find((k) => k.value === tracker.kind)?.label ?? tracker.kind));
</script>

<header class="flex flex-col gap-2" data-testid="accounts-summary">
    <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="flex min-w-0 flex-col gap-1">
            <h2 class="text-base font-semibold break-all">
                {#if display !== ""}{display}{:else}<span class="text-muted">{name.slice(0, cut + 1)}</span>{name.slice(cut + 1)}{/if}
            </h2>
            {#if display !== ""}<code class="text-xs break-all text-muted">{name}</code>{/if}
            <div class="flex flex-wrap gap-1 text-xs" data-testid="accounts-summary-chips">
                {#if type.code !== null}
                    {@const main = MAIN_OF[type.code]}
                    <span class="badge badge-sm {type.source === 'name' ? 'border-dashed badge-outline badge-warning' : 'badge-ghost'}">
                        {TYPE_LABELS[type.code]}
                        {#if main !== undefined}<span class="text-muted">{TYPE_LABELS[main]}</span>{/if}
                        {#if type.source === "inherited" && type.from !== null}<span class="text-muted">from {type.from}</span>{/if}
                        {#if type.source === "name"}<span class="text-muted">guessed from the name</span>{/if}
                        {#if type.source === "children"}<span class="text-muted">from its subaccounts</span>{/if}
                    </span>
                {:else if tracker !== null}
                    <span class="badge badge-ghost badge-sm" title="No type: kept out of the balance sheet and P&L">No money type</span>
                {/if}
                {#if tracker !== null}
                    <span class="badge badge-sm {tracker.source === 'inferred' ? 'border-dashed badge-outline' : 'badge-soft badge-info'}">
                        {#if tracker.source === "inferred"}Looks like a {kindLabel.toLowerCase()} tracker <span class="text-muted">inferred</span>{:else}Tracker
                            · {kindLabel}{/if}
                    </span>
                {/if}
                {#if entry === null}<span class="badge badge-outline badge-sm">Not declared</span>{/if}
                {#if closed !== null}<span class="badge badge-sm badge-neutral" data-testid="accounts-summary-closed">Closed {closed}</span>{/if}
            </div>
        </div>
        {#if info?.figure}
            <div class="flex flex-col items-end gap-0.5 text-right">
                <span class="text-xs text-muted">{info.figure.label}</span>
                <span class="font-mono text-lg tabular-nums">{info.figure.value}</span>
                {#if info.spark !== null}<Spark values={info.spark} kind={info.sparkKind} />{/if}
            </div>
        {/if}
    </div>
    <div class="flex flex-wrap gap-x-4 gap-y-1 text-xs">
        <span><span class="text-muted">Postings</span> {(info?.postings ?? 0).toLocaleString()}</span>
        {#if info?.first}<span><span class="text-muted">First</span> {info.first}</span>{/if}
        {#if info?.last}<span><span class="text-muted">Last</span> {info.last}</span>{/if}
        {#if entry !== null}
            <span>
                <span class="text-muted">Declared in</span>
                {#if onOpenFile !== null}
                    <button type="button" class="link font-mono" title="Open in the Journal (o)" onclick={onOpenFile}>{entry.journalId}:{entry.line}</button>
                {:else}
                    <span class="font-mono">{entry.journalId}:{entry.line}</span>
                {/if}
            </span>
        {:else}
            <span><span class="text-muted">Not declared</span> only used in postings</span>
        {/if}
    </div>
</header>
