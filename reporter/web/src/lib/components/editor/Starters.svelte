<!-- First run (plan 57 §7): a folder with no reports is offered starters
     from what its books hold (money, one card per tracker, a repository
     set), and New report… for presets and the gallery. -->
<script lang="ts">
    import {onMount} from "svelte";
    import ActionButton from "../ActionButton.svelte";
    import {fetchNewOptions} from "#lib/editor/api.js";
    import {editor} from "#lib/editor/editor.svelte.js";
    import type {Starter} from "#lib/editor/types.js";

    let starters = $state<Starter[] | null>(null);

    onMount(() => {
        fetchNewOptions(null)
            .then((o) => (starters = o.starters))
            .catch(() => (starters = []));
    });
</script>

<section class="flex w-full max-w-lg flex-col gap-3" aria-label="Starters" data-testid="starters">
    <h2 class="text-lg font-semibold">No reports yet</h2>
    {#if starters !== null && starters.length > 0}
        <p class="text-base-content/70">Start from what your books hold:</p>
        <ul class="flex flex-col gap-2">
            {#each starters as starter (starter.id)}
                <li>
                    <button
                        type="button"
                        data-control
                        class="btn h-auto w-full justify-start py-2 text-left"
                        data-testid="starter-{starter.id}"
                        onclick={() => void editor.create({kind: "starter", id: starter.id, folder: ""}, false)}
                    >
                        <span class="flex flex-col items-start">
                            <span>{starter.title}</span>
                            <span class="text-xs font-normal text-base-content/60">{starter.description}</span>
                        </span>
                    </button>
                </li>
            {/each}
        </ul>
    {/if}
    <ActionButton action="new-report" class="btn btn-primary" />
</section>
