<!-- The journal changed on disk and the engine couldn't read it: what is wrong
     and where, over the books as they were before. Goes away once the journal
     reads again. Dismiss hides this problem only; another one shows. Mounted
     once, in the layout, so every tab says it. -->
<script lang="ts">
    import {editing} from "#lib/stores/editing.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";

    const problem = $derived(journal.reloadError);
    const place = $derived(problem?.file == null ? null : problem.line === null ? problem.file : `${problem.file}, line ${problem.line}`);

    /** The dismissed problem, by identity: the store keeps one object per problem. */
    let dismissed = $state.raw<typeof problem>(null);

    // An edit tried meanwhile was refused and turned editing off for the
    // session, so ask again once the journal reads.
    let failed = false;
    $effect(() => {
        if (problem !== null) failed = true;
        else if (failed) {
            failed = false;
            void editing.probe();
        }
    });
</script>

{#if problem !== null && problem !== dismissed}
    <div class="toast toast-start z-40">
        <div class="alert max-w-md alert-warning" role="alert" data-testid="reload-error">
            <div class="min-w-0 grow text-sm break-words">
                <p class="font-medium">Your journal changed, but it couldn't be read.</p>
                {#if place !== null}<p>{place}:</p>{/if}
                <p class="whitespace-pre-wrap">{problem.message}</p>
                <p>You're seeing the books from before the change. You can't edit them here until this is fixed.</p>
            </div>
            <button type="button" class="btn shrink-0 btn-sm" onclick={() => (dismissed = problem)}>Dismiss</button>
        </div>
    </div>
{/if}
