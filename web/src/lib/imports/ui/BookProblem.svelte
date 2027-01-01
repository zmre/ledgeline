<script lang="ts">
    // One record that can't be read: what is wrong with it, what the import is
    // like without it, and a place to say what it should have been.
    import DateInput from "#ui/components/DateInput.svelte";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {effectOfLeavingOut, fixWords, readAmount, type ProblemRow} from "../bookProblems";
    import type {BookFix} from "../importTypes";

    let {
        row,
        id,
        active,
        open,
        app,
        disabled,
        onActivate,
        onFix,
        onSave,
        onSkip,
        onUndo,
        onRecord,
        onClose,
    }: {
        row: ProblemRow;
        id: string;
        active: boolean;
        /** Correcting it, or showing the record as the file has it. */
        open: "fix" | "record" | null;
        app: string;
        disabled: boolean;
        onActivate: () => void;
        onFix: () => void;
        onSave: (fix: BookFix) => void;
        onSkip: () => void;
        onUndo: () => void;
        onRecord: () => void;
        onClose: () => void;
    } = $props();

    const {problem} = $derived(row);
    const status = $derived(row.state);
    const tab = $derived(active ? 0 : -1);
    let typed = $state("");
    let refused = $state<string | null>(null);

    function takeFocus(node: HTMLElement): void {
        node.querySelector("input")?.focus();
    }

    function save(event: SubmitEvent): void {
        event.preventDefault();
        if (problem.fix === "date") {
            if (/^\d{4}-\d{2}-\d{2}$/.test(typed)) onSave({id: problem.id, date: typed});
            else refused = "Choose the whole date.";
            return;
        }
        const read = readAmount(typed);
        if ("problem" in read) refused = read.problem;
        else onSave({id: problem.id, amount: read.amount});
    }

    function onKeydown(event: KeyboardEvent): void {
        if (event.key !== "Escape") return;
        event.preventDefault();
        onClose();
    }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_click_events_have_key_events -->
<li
    {id}
    tabindex="-1"
    aria-current={active ? "true" : undefined}
    class={[
        "flex scroll-mt-2 scroll-mb-28 flex-col gap-1 border-l-4 px-2 py-2 outline-none @3xl:px-3",
        active ? "border-l-primary bg-primary/10" : "border-l-transparent",
    ]}
    onclick={onActivate}
    data-testid="qb-problem"
    data-state={status}
>
    <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <p class="min-w-0 grow basis-72 text-sm">
            <span class={status === "open" ? "text-warning" : "text-success"} aria-hidden="true">{status === "open" ? "!" : "✓"}</span>
            <span class="font-medium">Line {problem.line}{problem.account === null ? "" : `, ${problem.account}`}:</span>
            {#if status === "fixed" && row.fix !== null}{fixWords(row.fix)}, as you corrected it.
            {:else if status === "skipped"}left out ({problem.reason}).
            {:else}{problem.reason}.{/if}
        </p>
        <span class="flex flex-wrap gap-2">
            {#if status === "open"}
                {#if problem.fix !== null && open !== "fix"}
                    <button
                        type="button"
                        class="btn btn-xs"
                        tabindex={tab}
                        {disabled}
                        title={hint("Correct it", "Enter")}
                        onclick={onFix}
                        data-testid="book-fix"
                    >
                        {problem.fix === "date" ? "Give the date" : "Give the amount"}
                    </button>
                {/if}
                <button
                    type="button"
                    class="btn btn-ghost btn-xs"
                    tabindex={tab}
                    {disabled}
                    title={hint("Leave it out", "s")}
                    onclick={onSkip}
                    data-testid="book-skip"
                >
                    Leave it out
                </button>
            {:else}
                <button
                    type="button"
                    class="btn btn-ghost btn-xs"
                    tabindex={tab}
                    {disabled}
                    title={hint("Undo", "s")}
                    onclick={onUndo}
                    data-testid="book-problem-undo"
                >
                    Undo
                </button>
            {/if}
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                tabindex={tab}
                aria-expanded={open === "record"}
                title={hint("The record", "e")}
                onclick={onRecord}
            >
                {open === "record" ? "Hide the record" : "Show the record"}
            </button>
        </span>
    </div>
    {#if status !== "fixed"}
        <p class="text-xs text-muted" data-testid="book-effect">
            {effectOfLeavingOut(problem, app)}
            {#if status === "open" && problem.fix === null}Only the file can put it right: correct it there, and read the file again.{/if}
        </p>
    {/if}
    {#if open === "fix" && problem.fix !== null}
        <form class="flex flex-wrap items-center gap-2" onsubmit={save} use:takeFocus novalidate>
            {#if problem.fix === "date"}
                <DateInput bind:value={typed} size="sm" aria-label="Date" onkeydown={onKeydown} />
            {:else}
                <input
                    class="input w-40 tabular-nums input-sm"
                    bind:value={typed}
                    inputmode="decimal"
                    placeholder="-12.50"
                    aria-label="Amount"
                    autocomplete="off"
                    onkeydown={onKeydown}
                />
            {/if}
            <button type="submit" class="btn btn-sm">Save</button>
            <span class="text-xs text-muted">{problem.fix === "date" ? "The day it happened." : "With a minus for money going out."}</span>
            {#if refused !== null}<span class="text-sm text-error-text" role="alert">{refused}</span>{/if}
        </form>
    {/if}
    {#if open === "record" || open === "fix"}
        <pre class="rounded bg-base-200 p-2 text-xs whitespace-pre-wrap" data-testid="book-record">{problem.text}</pre>
    {/if}
</li>
