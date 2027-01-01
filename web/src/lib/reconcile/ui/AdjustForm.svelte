<script lang="ts">
    // Write the difference off instead of finding it: what will be written, in
    // words, and the account it goes against. The button has the focus, since
    // that account is nearly always the right one, and it is described by all
    // of the text above it, so a screen reader says what pressing it does.
    import type {Dec} from "#lib/domain/money.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import AccountInput from "#ui/components/AccountInput.svelte";
    import {ignoreRepeats} from "../keys";
    import type {Session} from "../types";
    import {asPrinted, longDay, moneyOf, size} from "../words";

    let {
        session,
        difference,
        onWrite,
        onClose,
    }: {
        session: Session;
        /** The statement less what is ticked, in the journal's sign. */
        difference: Dec;
        /** Write it. Answers why it wasn't, or null. */
        onWrite: (against: string) => Promise<string | null>;
        onClose: () => void;
    } = $props();

    const today = localToday();
    const id = $props.id();
    const amount = $derived(moneyOf(session.commodity, journal.reportStyles)(size(difference)));
    /** Which way it is off, as the statement counts: on a card or a loan, more is more owed. */
    const way = $derived(asPrinted(difference, session.owed).m < 0n ? "more" : "less");

    // Where it starts; what is typed after that is kept.
    // svelte-ignore state_referenced_locally
    let against = $state(session.adjustAgainst);
    let writing = $state(false);
    let refused = $state<string | null>(null);
    let button = $state<HTMLButtonElement | null>(null);

    $effect(() => button?.focus({preventScroll: true}));

    async function write(event: SubmitEvent): Promise<void> {
        event.preventDefault();
        if (writing || against.trim() === "") return;
        writing = true;
        refused = await onWrite(against.trim());
        writing = false;
    }
</script>

<!-- A key held down is one press: the next one is for what comes after, which is Finish. -->
<form
    onkeydown={ignoreRepeats}
    class="flex flex-col gap-2 border-t border-base-300 px-4 py-3 text-sm"
    aria-labelledby="{id}-title"
    onsubmit={(event) => void write(event)}
    data-testid="reconcile-adjust"
>
    <h2 id="{id}-title" class="font-semibold">Add an adjustment</h2>
    <p id="{id}-what" class="max-w-prose">
        Counting what you've ticked, your books show {session.owed ? "you owing " : ""}{amount}
        {way} than the statement. An entry of {amount}, dated {longDay(session.date, today)} and named “Balance adjustment”, will bring the difference to zero so
        you can finish.
    </p>
    <div class="flex flex-wrap items-end gap-3">
        <div class="flex w-72 max-w-full flex-col gap-1">
            <span class="text-xs text-muted" aria-hidden="true">Against this account</span>
            <AccountInput bind:value={against} accountNames={journal.openAccountNames} label="Against this account" onCancel={onClose} />
        </div>
        <button
            bind:this={button}
            type="submit"
            class="btn btn-sm"
            disabled={against.trim() === ""}
            aria-describedby="{id}-what {id}-against {id}-kinds"
            data-testid="reconcile-adjust-write"
        >
            {#if writing}<span class="loading loading-xs loading-spinner"></span>{/if}
            Add the {amount} entry
        </button>
        <button type="button" class="btn btn-ghost btn-sm" onclick={onClose}>Cancel</button>
    </div>
    <span id="{id}-against" class="sr-only">It goes against {against}.</span>
    <p id="{id}-kinds" class="text-xs text-muted">An equity account keeps it out of your income and spending. An expense or income account counts it there.</p>
    {#if refused !== null}<p class="text-error-text" role="alert" data-testid="reconcile-adjust-refused">{refused}</p>{/if}
</form>
