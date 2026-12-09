<!-- Open sample… (plan 57 §12): the sample folders, invented books written
     out as of today and opened. Keys: ↑/↓, j/k or Ctrl+N/P move; Enter opens;
     Esc closes. -->
<script lang="ts">
    import {imeComposing} from "#lib/keys/ime.js";
    import {onMount} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {fetchSamples, type SampleFolder} from "#lib/api.js";
    import {moveSelection} from "#lib/chooser.js";

    registerKeys({id: "open-sample", priority: PRIORITY.overlay, modal: true, bindings: []});

    let samples = $state<SampleFolder[] | null>(null);
    let error = $state<string | null>(null);
    let selected = $state(0);
    let list = $state<HTMLElement | null>(null);

    onMount(() => {
        fetchSamples()
            .then((s) => {
                samples = s;
                queueMicrotask(() => list?.querySelector<HTMLButtonElement>("button")?.focus());
            })
            .catch((e: unknown) => (error = e instanceof Error ? e.message : String(e)));
    });

    function choose(index: number): void {
        const sample = samples?.[index];
        if (sample !== undefined) void app.openSample(sample.id, sample.opens);
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const count = samples?.length ?? 0;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        let delta = 0;
        if (event.key === "ArrowDown" || event.key === "j" || (ctrl && event.key === "n")) delta = 1;
        else if (event.key === "ArrowUp" || event.key === "k" || (ctrl && event.key === "p")) delta = -1;
        if (delta !== 0) {
            event.preventDefault();
            selected = moveSelection(selected, delta, count);
            list?.querySelectorAll<HTMLButtonElement>("button")[selected]?.focus();
        } else if (event.key === "Enter") {
            event.preventDefault();
            choose(selected);
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Open sample"
    data-testid="open-sample"
    use:dismissible={{onDismiss: () => (app.sampleOpen = false), trap: true}}
>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-box flex max-w-xl flex-col gap-3 p-4" {onkeydown}>
        <h3 class="text-lg font-semibold">Open a sample</h3>
        <p class="text-sm text-base-content/70">
            Invented books and their reports, written as of today into a folder of their own. Open one to look around; nothing touches your own files.
        </p>
        {#if error !== null}<p class="text-error" role="alert">{error}</p>{/if}
        <ul class="menu w-full p-0" role="listbox" aria-label="Samples" bind:this={list}>
            {#each samples ?? [] as sample, i (sample.id)}
                <li role="option" aria-selected={i === selected}>
                    <button
                        type="button"
                        data-control
                        class="flex flex-col items-start gap-0"
                        class:menu-active={i === selected}
                        data-testid="sample-{sample.id}"
                        onclick={() => choose(i)}
                        onfocus={() => (selected = i)}
                    >
                        <span>{sample.title}</span>
                        <span class="text-xs text-base-content/60">{sample.description}</span>
                    </button>
                </li>
            {:else}
                <li class="p-2 text-sm text-base-content/60">{error === null ? "Loading…" : ""}</li>
            {/each}
        </ul>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (app.sampleOpen = false)}></button>
</div>
