<!-- Why a block can't be drawn, in the engine's words: a warning for what the
     user can choose again or open in Reporter, an error for a report that has
     something wrong in it. -->
<script lang="ts">
    import type {Snippet} from "svelte";
    import type {ReportProblem} from "./customReport";

    let {problem, children}: {problem: ReportProblem; children?: Snippet} = $props();

    const failed = $derived(problem.kind === "failed");
</script>

<div
    class="alert flex flex-col items-start gap-2 rounded-box px-3 py-3 text-sm {failed ? 'alert-error' : 'alert-warning'}"
    role={failed ? "alert" : "status"}
    data-testid="custom-problem"
    data-kind={problem.kind}
>
    <span class="wrap-anywhere whitespace-pre-line">{problem.message}</span>
    {#if problem.kind === "noJournal"}<span>Choose its journal in Ledgeline Reporter.</span>{/if}
    {@render children?.()}
</div>
