<script lang="ts">
    // One name of the file with where it goes: `BookMap` owns the cursor, the
    // keys and what is open; this places the values and forwards the presses.
    //
    // Wide, it is a line. Narrow, two: the name and what it is, then the
    // account and what it adds up to.
    import AccountInput from "#ui/components/AccountInput.svelte";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {
        asksToCompare,
        counted,
        groupDigits,
        KIND_WORDS,
        kindChoices,
        reconciledWords,
        sameAmount,
        totalWords,
        withDigitsGrouped,
        yearsWords,
        type MapRow,
        type NameInTree,
    } from "../bookMapping";
    import {sameBalanceWords} from "../bookArrival";
    import type {ArrivalSum, QbReconciled, SourceExample, SourceKind} from "../importTypes";
    import KindPicker from "./KindPicker.svelte";
    import SourceExamples from "./SourceExamples.svelte";

    let {
        row,
        place,
        id,
        active,
        selected,
        open,
        draft = $bindable(""),
        problem,
        accountNames,
        examples,
        answered,
        reconciled,
        sum,
        app,
        matches,
        listType,
        disabled,
        onActivate,
        onSelect,
        onEdit,
        onDraftDone,
        onDraftCancel,
        onKind,
        onPick,
        onAccept,
        onUndo,
        onExamples,
        onMatches,
        onClose,
    }: {
        row: MapRow;
        place: NameInTree;
        id: string;
        /** The keyboard is on it. */
        active: boolean;
        selected: boolean;
        /** Which part of it is open. */
        open: "account" | "kind" | "examples" | null;
        /** The account being typed. */
        draft: string;
        problem: string | null;
        accountNames: string[];
        examples: readonly SourceExample[] | "loading" | "failed" | null;
        /** The user answered it here, so there is something to take back. */
        answered: boolean;
        /** What the source says is reconciled in it. */
        reconciled: QbReconciled | null;
        /** What it comes to, beside what the file has for it. */
        sum: ArrivalSum | null;
        /** The app the file came from, in the middle of a sentence. */
        app: string;
        /** Whether that matches the user's statement, as they said. */
        matches: boolean | null;
        /** What QuickBooks' Account List says it is, or null. */
        listType: string | null;
        disabled: boolean;
        onActivate: () => void;
        onSelect: () => void;
        onEdit: () => void;
        onDraftDone: () => void;
        onDraftCancel: () => void;
        onKind: () => void;
        onPick: (kind: SourceKind) => void;
        onAccept: () => void;
        onUndo: () => void;
        onExamples: () => void;
        onMatches: (matches: boolean) => void;
        onClose: () => void;
    } = $props();

    const {source} = $derived(row);
    const waiting = $derived(row.section === "check" && !row.settled);
    const tab = $derived(active ? 0 : -1);
    const statement = $derived(source.statement);
</script>

<!-- The row takes the focus as the cursor moves to it; its keys are `BookMap`'s. A click anywhere in it moves the cursor here. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_click_events_have_key_events -->
<li
    {id}
    tabindex="-1"
    aria-current={active ? "true" : undefined}
    class={[
        "flex scroll-mt-2 scroll-mb-28 flex-col gap-1 border-l-4 px-2 py-1.5 outline-none @3xl:px-3",
        active ? "border-l-primary bg-primary/10" : selected ? "border-l-transparent bg-primary/5" : "border-l-transparent",
    ]}
    onclick={onActivate}
    data-testid="book-row"
    data-name={source.name}
    data-settled={row.settled}
>
    <div
        class="grid grid-cols-[1.25rem_minmax(0,1fr)_auto] items-center gap-x-2 @3xl:grid-cols-[1.25rem_minmax(0,1.1fr)_minmax(0,1.3fr)_minmax(0,13rem)_11rem_9rem]"
    >
        <span class="flex justify-center text-sm">
            {#if active || selected}
                <input
                    type="checkbox"
                    class="checkbox checkbox-xs"
                    checked={selected}
                    tabindex={tab}
                    {disabled}
                    aria-label={`Select ${source.name}`}
                    title={hint("Select several to answer them together", "x")}
                    onchange={onSelect}
                    data-testid="book-select"
                />
            {:else if row.section === "check"}<span class={waiting ? "text-warning" : "text-success"} aria-hidden="true">{waiting ? "?" : "✓"}</span>{/if}
        </span>
        <span class="min-w-0 truncate text-sm font-medium" style:padding-left="{place.depth * 1.1}rem" title={source.description ?? source.name}>
            {place.label}
            {#if waiting}<span class="sr-only">, to check</span>{/if}
        </span>
        <!-- Kind: second on a phone, fourth on a wide page. -->
        <span class="min-w-0 justify-self-end @3xl:order-1 @3xl:justify-self-start">
            <button
                type="button"
                class="btn max-w-full min-w-0 justify-start gap-1 btn-ghost px-1.5 text-left font-normal btn-xs"
                tabindex={tab}
                {disabled}
                aria-expanded={open === "kind"}
                title={hint("What it is", "t")}
                onclick={onKind}
                data-testid="book-kind"
            >
                <span class="truncate">{row.kind === null ? "What is it?" : KIND_WORDS[row.kind].label}</span>
                <span class="text-muted" aria-hidden="true">▾</span>
            </button>
        </span>
        <span class="col-start-2 min-w-0 @3xl:col-start-auto">
            {#if open === "account"}
                <AccountInput
                    bind:value={draft}
                    {accountNames}
                    size="xs"
                    label={`Account for ${source.name}`}
                    autofocus
                    onCommit={onDraftDone}
                    onCancel={onDraftCancel}
                />
            {:else}
                <button
                    type="button"
                    class={[
                        "btn max-w-full min-w-0 justify-start btn-ghost px-1.5 text-left font-mono font-normal btn-xs",
                        row.account === null && !row.pending && "font-sans font-medium underline decoration-warning decoration-2 underline-offset-4",
                    ]}
                    tabindex={tab}
                    {disabled}
                    title={hint(row.account ?? "Choose an account", "Enter")}
                    onclick={onEdit}
                    data-testid="book-account"
                >
                    {#if row.pending}<span class="loading loading-xs loading-dots"></span><span class="sr-only">Working out the account</span>
                    {:else}<span class="truncate">{row.account ?? "Choose an account"}</span>{/if}
                </button>
            {/if}
        </span>
        <span class="hidden min-w-0 truncate text-xs text-muted @3xl:order-1 @3xl:block" title={`${source.firstDate} to ${source.lastDate}`}>
            {counted(source.entries, "entry", "entries")}, {yearsWords(source.firstDate, source.lastDate)}
        </span>
        <span class="justify-self-end text-right text-xs whitespace-nowrap tabular-nums @3xl:order-1 @3xl:text-sm" data-testid="book-total">
            <span class="text-muted @3xl:hidden">{`${counted(source.entries, "entry", "entries")} · `}</span>{totalWords(row)}
        </span>
    </div>

    {#if problem !== null}
        <p class="pl-7 text-sm text-error-text" role="alert" data-testid="book-row-problem">{problem}</p>
    {/if}
    {#if waiting && source.check !== null}
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1 pl-7">
            <p class="min-w-0 grow basis-72 text-sm text-muted" data-testid="book-check">
                {source.check.message}{#if listType !== null}
                    <span data-testid="qb-unmapped-list-type">{` The Account List says: ${listType}.`}</span>{/if}
            </p>
            <span class="flex flex-wrap gap-2">
                {#if row.account !== null || row.pending}
                    <button
                        type="button"
                        class="btn btn-xs"
                        tabindex={tab}
                        {disabled}
                        title={hint("Looks right", "y")}
                        onclick={onAccept}
                        data-testid="book-accept"
                    >
                        Looks right
                    </button>
                {/if}
                <button
                    type="button"
                    class="btn btn-ghost btn-xs"
                    tabindex={tab}
                    aria-expanded={open === "examples"}
                    title={hint("Examples", "e")}
                    onclick={onExamples}
                    data-testid="book-examples-toggle"
                >
                    {open === "examples" ? "Hide examples" : "Show examples"}
                </button>
            </span>
        </div>
    {/if}
    {#if answered && row.section === "check"}
        <div class="flex flex-wrap items-center gap-x-3 pl-7 text-xs text-muted">
            <span>{row.pending ? "Working out where it goes." : "As you said."}</span>
            <button type="button" class="btn btn-ghost btn-xs" tabindex={tab} {disabled} title={hint("Undo", "z")} onclick={onUndo} data-testid="book-undo">
                Undo
            </button>
        </div>
    {/if}
    {#if row.sharedWith.length > 0}
        <p class="pl-7 text-xs text-muted" data-testid="book-shared">
            Goes to the same account as {row.sharedWith.slice(0, 3).join(", ")}{row.sharedWith.length > 3 ? ` and ${row.sharedWith.length - 3} more` : ""}.
        </p>
    {/if}
    {#if reconciled !== null}
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1 pl-7 text-sm" data-testid="book-reconciled">
            <p class="min-w-0 grow basis-72">
                {reconciledWords(reconciled, matches !== null)}
                {#if matches === true}<span class="text-success">✓ Matches your statement.</span>{:else if matches === false}<span class="font-medium">
                        Doesn't match your statement.
                    </span>{/if}
                {#if statement !== null && statement.date === reconciled.through && reconciled.balance !== null && !sameAmount(statement.balance, reconciled.balance)}
                    <span class="font-medium">The file's own statement gives {groupDigits(statement.balance)} for that day.</span>
                {/if}
            </p>
            {#if matches === null && asksToCompare(reconciled)}
                <span class="flex gap-2">
                    <button
                        type="button"
                        class="btn btn-xs"
                        tabindex={tab}
                        title={hint("It matches", "y")}
                        onclick={() => onMatches(true)}
                        data-testid="book-matches-yes"
                    >
                        Yes
                    </button>
                    <button
                        type="button"
                        class="btn btn-xs"
                        tabindex={tab}
                        title={hint("It doesn't match", "n")}
                        onclick={() => onMatches(false)}
                        data-testid="book-matches-no"
                    >
                        No
                    </button>
                </span>
            {:else if matches !== null}
                <button type="button" class="btn btn-ghost btn-xs" tabindex={tab} onclick={() => onMatches(!matches)} data-testid="book-matches-change">
                    Change
                </button>
            {/if}
            {#if matches === false}
                <p class="basis-full text-muted" data-testid="book-mismatch-help">
                    You can still import. Afterwards, open this account on the Reconcile page with your statement beside you, and it helps you find what
                    differs. If the app you exported from shows a different figure for that day, the file may be old. Export it again and read it here.
                </p>
            {/if}
        </div>
    {/if}
    {#if sum !== null}
        <p class={["pl-7 text-sm", sum.difference === null ? "text-muted" : sum.isKnown ? "" : "font-medium text-warning"]} data-testid="book-sum">
            {sameBalanceWords(sum, app, reconciled !== null) ?? withDigitsGrouped(sum.message)}
        </p>
    {/if}
    {#if open === "kind"}
        <div class="pl-7">
            <KindPicker kinds={kindChoices(source)} current={row.kind} label={`What ${source.name} is`} {onPick} {onClose} />
        </div>
    {:else if open === "examples"}
        <div class="pl-7"><SourceExamples name={source.name} {examples} /></div>
    {/if}
</li>
