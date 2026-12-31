<script lang="ts">
    // "You're off by $5.00. Here's what it could be." What the engine knows is
    // said as it is; everything else is a question with a button that acts on
    // it. A search that stopped early says so. Last, and apart from the rest,
    // the way out that hides the difference rather than finding it.
    import type {Snippet} from "svelte";
    import type {Dec} from "#lib/domain/money.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {sheet} from "../sheet.svelte";
    import type {Explanation} from "../types";
    import {longDay, moneyOf, size} from "../words";

    let {
        commodity,
        difference,
        canEdit,
        onFix,
        onClose,
        adjust,
    }: {
        commodity: string;
        difference: Dec;
        canEdit: boolean;
        onFix: (explanation: Explanation) => void;
        onClose: () => void;
        /** The button that writes the difference off instead. */
        adjust: Snippet;
    } = $props();

    const today = localToday();
    const money = $derived(moneyOf(commodity, journal.reportStyles));
    const explained = $derived(sheet.explained);
    /** What can be done about it here: a read-only journal's entries can still be looked at. */
    const ideas = $derived((explained?.explanations ?? []).filter((idea) => canEdit || (idea.fix.type !== "delete" && idea.fix.type !== "add")));

    function labelOf({fix}: Explanation): string {
        switch (fix.type) {
            case "tick":
                return fix.ids.length === 1 ? "Tick it" : "Tick them";
            case "untick":
                return fix.ids.length === 1 ? "Untick it" : "Untick them";
            case "show":
                return "Show me";
            case "delete":
                return "Delete the second one";
            case "statement":
                return `Use ${money(fix.statement)}`;
            case "date":
                return `Use ${longDay(fix.date, today)}`;
            case "add":
                return "Add it";
            case "changed":
                return "See what changed";
        }
    }
</script>

<section
    class="flex max-h-[45dvh] flex-col gap-3 overflow-y-auto border-t border-base-300 px-4 py-3"
    aria-label="What it could be"
    data-testid="reconcile-help"
>
    <div class="flex items-start gap-3">
        <h2 class="grow font-semibold">You're off by {money(size(difference))}. {ideas.length > 0 ? "Here's what it could be." : ""}</h2>
        {#if sheet.explaining}<span class="loading loading-sm loading-spinner" aria-label="Looking"></span>{/if}
        <button type="button" class="btn btn-square btn-ghost btn-xs" aria-label="Close" title="Close (Esc)" onclick={onClose}>✕</button>
    </div>
    {#if sheet.explainError !== null}<p class="text-sm text-error-text" role="alert">{sheet.explainError}</p>{/if}
    {#if ideas.length > 0}
        <ol class="flex flex-col gap-2" data-testid="reconcile-ideas">
            {#each ideas as idea, i (idea.kind + idea.message)}
                <li class="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm" data-kind={idea.kind}>
                    <kbd class="kbd shrink-0 kbd-xs">{i + 1}</kbd>
                    <span class="min-w-48 flex-1 basis-80">{idea.message}</span>
                    <button type="button" class="btn shrink-0 btn-xs" onclick={() => onFix(idea)}>{labelOf(idea)}</button>
                </li>
            {/each}
        </ol>
    {:else if explained !== null && !explained.partial && !sheet.explaining}
        <p class="text-sm text-base-content/80">Nothing in your books comes to exactly that. Check the entries against the paper one line at a time.</p>
    {/if}
    {#if explained?.partial === true}
        <p class="text-xs text-muted" data-testid="reconcile-partial">
            There was too much to look through in time, so this may not be everything. Tick what you are sure of and it looks again.
        </p>
    {/if}
    <div>{@render adjust()}</div>
</section>
