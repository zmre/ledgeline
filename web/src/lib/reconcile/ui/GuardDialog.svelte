<script lang="ts">
    // "March is already reconciled": the one dialog every change that would
    // reach a finished statement goes through (see `guard.svelte.ts`), over
    // whatever asked. `ChangeGuard.svelte` shows it.
    //
    // The question is about the bank's paper, not about bookkeeping: was this on
    // it? Each answer says what it will do. Letters work as well as Tab and
    // Enter, and Escape backs out without saving.
    import {isZero} from "#lib/domain/money.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {guard, reopenable, type GuardAnswer, type GuardQuestion} from "../guard.svelte";
    import type {Affected} from "../types";
    import {accountName, asSentence, longDay, moneyOf, periodInline, periodName, size} from "../words";

    let {question}: {question: GuardQuestion} = $props();

    const today = localToday();

    interface Choice {
        answer: GuardAnswer;
        key: string;
        label: string;
        /** What it does, in a line. */
        note: string;
    }

    const first = (asked: GuardQuestion): Affected | null => (asked.kind === "period" ? asked.affected[0] : null);

    function choicesOf(asked: GuardQuestion): Choice[] {
        if (asked.kind === "status")
            return [{answer: "save", key: "c", label: "Change it anyway", note: "The statement still matches. Only the mark changes."}];
        if (asked.kind === "import")
            return [{answer: "save", key: "i", label: "Import them anyway", note: "Then put the statement right on the Reconcile page."}];
        const choices: Choice[] = [];
        const again = reopenable(asked.affected);
        if (asked.canSetAside) {
            const next = asked.change === "delete" ? "Delete it, and keep the statement as it is." : "Save it, and keep it for the next statement.";
            choices.push({answer: "setAside", key: "n", label: "No, it wasn't on that statement", note: next});
        }
        if (again !== null) {
            const save = asked.change === "delete" ? "Delete it" : "Save it";
            choices.push({
                answer: "reopen",
                key: "y",
                label: `${asked.canSetAside ? "Yes, check" : "Check"} ${periodInline(again.date, today)} again`,
                note: `${save}, then go through the statement once more.`,
            });
        }
        if (choices.length === 0) {
            choices.push({
                answer: "save",
                key: "s",
                label: asked.change === "delete" ? "Delete it anyway" : "Save it anyway",
                note: "The statement will no longer match until you put it right. You can undo this.",
            });
        }
        return choices;
    }
    const choices = $derived(choicesOf(question));
    const has = (wanted: GuardAnswer): boolean => choices.some((choice) => choice.answer === wanted);

    /** What backing out is called: the change it stops. */
    function wayOut(asked: GuardQuestion): string {
        if (asked.kind === "status") return "Leave it";
        if (asked.kind === "import") return "Don't import";
        return asked.change === "delete" ? "Don't delete" : "Don't save";
    }
    const cancel = $derived(wayOut(question));

    /** "Checking through March 31, off by $9.00". */
    function reach(period: Affected): string {
        const off = isZero(period.statementOff) ? period.bookOff : period.statementOff;
        const amount = isZero(off) ? "" : `, off by ${moneyOf(period.commodity, journal.reportStyles)(size(off))}`;
        return `${accountName(period.account)} through ${longDay(period.date, today)}${amount}`;
    }

    function answer(choice: GuardAnswer): void {
        guard.answer(choice);
    }

    registerKeys({
        id: "reconciled-guard",
        // Over the review card and the matcher, which are overlays too.
        priority: PRIORITY.overlay + 2,
        modal: true,
        bindings: [
            {keys: "n", label: "It wasn't on that statement", group: "Reconcile", enabled: () => has("setAside"), run: () => answer("setAside")},
            {keys: "y", label: "Check the statement again", group: "Reconcile", enabled: () => has("reopen"), run: () => answer("reopen")},
            {
                keys: choices.find((choice) => choice.answer === "save")?.key ?? "s",
                label: "Save it anyway",
                group: "Reconcile",
                enabled: () => has("save"),
                run: () => answer("save"),
            },
            {keys: "Escape", label: cancel, group: "Reconcile", run: () => answer("cancel")},
        ],
    });

    /** A held Enter that saved the edit must not also answer the question it raised. */
    function ignoreRepeat(event: KeyboardEvent): void {
        if (event.repeat && (event.key === "Enter" || event.key === " ")) event.preventDefault();
    }
</script>

<!-- Over Lock Books' question too, whose "Save" can be what raised this. -->
<div
    class="modal-open modal z-[1910] modal-bottom sm:modal-middle"
    role="dialog"
    aria-modal="true"
    aria-labelledby="guard-title"
    aria-describedby="guard-body"
    data-testid="reconciled-guard"
    use:dismissible={{trap: true, initial: "[data-choice]", onDismiss: () => answer("cancel")}}
>
    <div class="modal-box flex max-w-lg flex-col gap-4 pb-[calc(1.5rem+var(--ll-bottom-inset,0px))]" role="presentation" onkeydown={ignoreRepeat}>
        <div class="flex flex-col gap-1.5">
            {#if question.kind === "status"}
                <h2 id="guard-title" class="text-lg font-semibold">This entry is reconciled</h2>
                <p id="guard-body" class="text-sm text-base-content/80">
                    Its mark says the bank has seen it, and it is on a statement that matched. Take the mark off?
                </p>
            {:else if question.kind === "import"}
                <h2 id="guard-title" class="text-lg font-semibold">Some of this is already reconciled</h2>
                <p id="guard-body" class="text-sm text-base-content/80">{question.message}</p>
            {:else}
                {@const period = first(question)}
                <h2 id="guard-title" class="text-lg font-semibold">
                    {period === null ? "This is already reconciled" : `${periodName(period.date, today)} is already reconciled`}
                </h2>
                <div id="guard-body" class="flex flex-col gap-1.5 text-sm text-base-content/80">
                    <p>
                        {#if !question.canSetAside && reopenable(question.affected) !== null}
                            {question.change === "delete" ? "Without this" : "With this change"}, the entries you ticked no longer add up to the statement.
                        {:else if !question.canSetAside && question.why !== null}
                            {asSentence(question.why)}
                        {:else if question.change === "delete"}
                            Deleting this changes what was on the statement. Was it really on it?
                        {:else}
                            This changes what was on the statement. Was this entry on it?
                        {/if}
                    </p>
                    <ul class="flex flex-col gap-0.5 text-muted">
                        {#each question.affected as reached (`${reached.account} ${reached.commodity}`)}
                            <li>{reach(reached)}</li>
                        {/each}
                    </ul>
                </div>
            {/if}
        </div>
        <div class="flex flex-col gap-2">
            {#each choices as choice, i (choice.answer)}
                <button
                    type="button"
                    class={[
                        "group flex w-full items-center gap-3 rounded-box border px-4 py-3 text-left transition-colors",
                        i === 0 ? "border-primary/60 bg-primary/5 hover:bg-primary/10" : "border-base-300 hover:bg-base-200",
                    ]}
                    data-choice={choice.answer}
                    onclick={() => answer(choice.answer)}
                >
                    <span class="flex min-w-0 grow flex-col">
                        <span class="font-medium">{choice.label}</span>
                        <span class="text-xs text-muted">{choice.note}</span>
                    </span>
                    <kbd class="kbd shrink-0 kbd-sm" aria-hidden="true">{choice.key}</kbd>
                </button>
            {/each}
        </div>
        <div class="flex justify-end">
            <button type="button" class="btn btn-ghost btn-sm" data-testid="guard-cancel" onclick={() => answer("cancel")}>
                {cancel}
                <kbd class="font-sans text-xs opacity-60" aria-hidden="true">esc</kbd>
            </button>
        </div>
    </div>
    <button type="button" class="modal-backdrop" onclick={() => answer("cancel")} aria-label={cancel} tabindex="-1"></button>
</div>
