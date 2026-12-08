<!-- "Add `commodity mi`?" (Patrick, 2026-12-07): asked when an entry or a
     new tracker uses a unit no `commodity` directive declares. hledger takes
     it either way; `hledger check commodities` would flag it. Reporter never
     declares one without this yes. `Enter` adds, `Escape` doesn't. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {track} from "../store.svelte.js";

    registerKeys({id: "commodity-prompt", priority: PRIORITY.overlay, modal: true, bindings: []});

    const unit = $derived(track.commodity?.unit ?? "");

    // `autofocus` only works on page load; a prompt opened later focuses Add itself.
    let add = $state<HTMLButtonElement | null>(null);
    onMount(() => add?.focus());
</script>

<div
    class="modal-open modal"
    role="alertdialog"
    aria-modal="true"
    aria-label="Declare the unit"
    data-testid="commodity-prompt"
    use:dismissible={{onDismiss: () => void track.answerCommodity(false), trap: true}}
>
    <div class="modal-box max-w-md">
        <h3 class="mb-2 text-lg font-semibold">Add <code>commodity {unit}</code>?</h3>
        <p class="mb-4 text-sm text-base-content/70">
            No <code>commodity</code> directive declares <strong>{unit}</strong>. hledger reads it anyway, but <code>hledger check commodities</code> will flag it.
            Reporter can add the directive beside your others.
        </p>
        <div class="flex justify-end gap-2">
            <button type="button" class="btn btn-sm" data-control onclick={() => void track.answerCommodity(false)}>Not now</button>
            <button
                type="button"
                class="btn btn-primary btn-sm"
                data-control
                bind:this={add}
                onclick={() => void track.answerCommodity(true)}
                data-testid="commodity-add"
            >
                Add commodity {unit}
            </button>
        </div>
    </div>
</div>
