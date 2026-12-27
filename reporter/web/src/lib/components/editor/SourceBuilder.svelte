<!-- The Source tab: the guided builder, two-way
     synced with the raw source. Five steps (What, Measure, When, Group by,
     Commodity; Display is the next tab), each changing the form; the server
     writes the source from it and judges it with the validator `check` uses,
     and the drawer's preview redraws. A raw edit re-reads the steps from
     the source. The step bar jumps to a step (←/→ move along it, Enter opens); mod+] and
     mod+[ go to the next and previous step from anywhere in the drawer. -->
<script lang="ts">
    import {keysText} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {onMount, tick, untrack} from "svelte";
    import {STEPS, STEP_LABELS, isCommodityWarning, type Step} from "#lib/editor/builder.js";
    import {editor, type BlockDraft} from "#lib/editor/editor.svelte.js";
    import type {SourceForm} from "#lib/editor/types.js";
    import CommodityStep from "./builder/CommodityStep.svelte";
    import GroupStep from "./builder/GroupStep.svelte";
    import MeasureStep from "./builder/MeasureStep.svelte";
    import WhatStep from "./builder/WhatStep.svelte";
    import WhenStep from "./builder/WhenStep.svelte";
    import {builderNav} from "./builder/nav.svelte.js";

    let {draft}: {draft: BlockDraft} = $props();

    const uid = $props.id();
    const schema = $derived(editor.schema);
    const form = $derived(draft.form);
    const command = $derived(schema?.commands.find((c) => c.name === form?.command) ?? null);
    const takes = (flag: string): boolean => command?.flags.includes(flag) ?? false;
    let rawOpen = $state(true);
    let root = $state<HTMLElement | null>(null);

    onMount(() => {
        void builderNav.loadBooks(draft.path);
    });

    // A step asked for (mod+], a warning's button): show it and focus its
    // first control. Only the request is tracked.
    $effect(() => {
        if (builderNav.focusRequest === 0) return;
        const step = untrack(() => builderNav.step);
        void tick().then(() => {
            const section = root?.querySelector<HTMLElement>(`[data-step="${step}"]`);
            section?.scrollIntoView({block: "nearest"});
            section?.querySelector<HTMLElement>("input:not([type=hidden]), select, textarea, button")?.focus();
        });
    });

    function apply(next: SourceForm): void {
        void draft.applyForm(next);
    }
    function change(patch: Partial<SourceForm>): void {
        if (form === null) return;
        apply({...form, ...patch});
    }

    function onStepKey(event: KeyboardEvent, step: Step): void {
        const at = STEPS.indexOf(step);
        const go = (index: number): void => {
            event.preventDefault();
            const next = STEPS[(index + STEPS.length) % STEPS.length];
            builderNav.step = next;
            document.getElementById(`${uid}-tab-${next}`)?.focus();
        };
        if (event.key === "ArrowRight" || event.key === "ArrowDown") go(at + 1);
        else if (event.key === "ArrowLeft" || event.key === "ArrowUp") go(at - 1);
        else if (event.key === "Home") go(0);
        else if (event.key === "End") go(STEPS.length - 1);
    }

    const commodityWarnings = $derived(draft.warnings.filter(isCommodityWarning));
</script>

<div class="flex flex-col gap-3 text-sm" data-testid="source-builder" bind:this={root}>
    {#if form === null}
        <p class="rounded bg-base-200 p-2 text-base-content/70">Fix the command below to use the builder.</p>
    {:else}
        <nav class="flex flex-wrap gap-1" aria-label="Builder steps">
            {#each STEPS as step, i (step)}
                <button
                    type="button"
                    id="{uid}-tab-{step}"
                    data-control
                    class="btn btn-xs {builderNav.step === step ? 'btn-primary' : 'btn-ghost'}"
                    aria-current={builderNav.step === step ? "step" : undefined}
                    tabindex={builderNav.step === step ? 0 : -1}
                    title={hint(STEP_LABELS[step], `${keysText("mod+]")} next, ${keysText("mod+[")} previous`)}
                    data-testid="builder-tab-{step}"
                    onclick={() => builderNav.open(step)}
                    onkeydown={(e) => onStepKey(e, step)}
                >
                    {i + 1}. {STEP_LABELS[step]}
                </button>
            {/each}
        </nav>

        {#each STEPS as step, i (step)}
            <section
                id="{uid}-step-{step}"
                aria-labelledby="{uid}-tab-{step}"
                data-step={step}
                data-testid="builder-step-{step}"
                class="flex flex-col gap-2 rounded-box border p-3 {builderNav.step === step ? 'border-primary/50' : 'border-base-300'}"
                onfocusin={() => (builderNav.step = step)}
            >
                <h4 class="font-semibold">{i + 1}. {STEP_LABELS[step]}</h4>
                {#if step === "what"}
                    <WhatStep {draft} {form} {change} {takes} />
                {:else if step === "measure"}
                    <MeasureStep {form} {apply} {takes} />
                {:else if step === "when"}
                    <WhenStep {form} {apply} {change} />
                {:else if step === "group"}
                    <GroupStep {form} {apply} {takes} />
                {:else}
                    <CommodityStep {form} {apply} {change} {takes} />
                {/if}
            </section>
        {/each}

        {#if form.other.length > 0}
            <p class="text-base-content/70">Other flags, kept as written: <code>{form.other.join(" ")}</code></p>
        {/if}
        <p class="text-xs text-base-content/60">Then choose how it looks on the {hint("Display tab", keysText("mod+2"))}.</p>
    {/if}
    {#if draft.argsFiles.length > 0}
        <p class="rounded bg-info/10 p-2" role="note" data-testid="args-note">
            Arguments come from {draft.argsFiles.map((f) => `@${f}`).join(", ")}. Changing the builder writes them into the block instead; when you save,
            Reporter removes the file if nothing else in the folder uses it.
        </p>
    {/if}

    <div class="flex flex-col gap-1">
        <div class="flex items-center gap-2">
            <span class="mr-auto">Command</span>
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                data-control
                aria-expanded={rawOpen}
                aria-controls="{uid}-raw"
                data-testid="builder-raw-toggle"
                onclick={() => (rawOpen = !rawOpen)}
            >
                {rawOpen ? "Hide" : "Show"} the command
            </button>
        </div>
        <textarea
            id="{uid}-raw"
            class="textarea w-full font-mono textarea-sm"
            class:hidden={!rawOpen}
            rows="2"
            spellcheck="false"
            aria-label="Command"
            data-testid="raw-source"
            aria-describedby="{uid}-error"
            aria-invalid={draft.sourceError !== null}
            value={draft.source}
            oninput={(e) => draft.setSource((e.currentTarget as HTMLTextAreaElement).value)}></textarea>
    </div>
    <p id="{uid}-error" class="min-h-5 text-error" role="alert" data-testid="source-error">{draft.sourceError ?? ""}</p>
    {#each draft.warnings as warning (warning)}
        <p class="text-xs text-warning">
            {warning}
            {#if commodityWarnings.includes(warning)}
                <button
                    type="button"
                    class="btn ml-1 btn-ghost btn-xs"
                    data-control
                    data-testid="choose-commodity"
                    onclick={() => builderNav.open("commodity")}
                >
                    Choose a commodity
                </button>
            {/if}
        </p>
    {/each}
</div>
