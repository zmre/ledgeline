<script lang="ts">
    // The records of a whole-book export that can't be read: before an import,
    // what it will leave out, and after one, what it did.
    import {problemsHeading} from "../qbJournalModel";
    import type {QbProblem} from "../importTypes";

    let {
        problems,
        count,
        imported = false,
    }: {
        /** The first of them; `count` may be more. */
        problems: readonly QbProblem[];
        count: number;
        /** The import has been made. */
        imported?: boolean;
    } = $props();

    const unlisted = $derived(count - problems.length);
</script>

{#if count > 0}
    <div class="flex flex-col gap-1 rounded-box border border-warning/60 p-3 text-sm" role="status" data-testid="qb-problems">
        <p class="font-medium text-warning">{problemsHeading(count, imported)}</p>
        <p>
            To bring {count === 1 ? "it" : "them"} in, correct {count === 1 ? "it" : "them"} in the file, or in the app it came from, and import again. What is already
            in the journal is skipped.
        </p>
        <details open={count <= 5}>
            <summary class="cursor-pointer">What {count === 1 ? "it says" : "they say"}</summary>
            <ul class="mt-1 flex flex-col gap-2">
                {#each problems as problem, i (i)}
                    <li data-testid="qb-problem">
                        <span>Line {problem.line}{problem.account === null ? "" : `, ${problem.account}`}: {problem.reason}</span>
                        <pre class="rounded bg-base-200 p-2 text-xs whitespace-pre-wrap">{problem.text}</pre>
                    </li>
                {/each}
            </ul>
            {#if unlisted > 0}
                <p class="mt-1 text-muted">And {unlisted} more.</p>
            {/if}
        </details>
    </div>
{/if}
