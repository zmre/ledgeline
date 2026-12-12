<script lang="ts">
    // The Problems cutoff: `[books] ignore-problems-through` in
    // `ledgeline.toml`. Every warning and info on an entry dated on or before
    // it is hidden (errors never are). It is NOT the closing date
    // (`closed-through`, which locks recognition and invoices): the two are
    // separate settings, and "Use closing date" copies one into the other in
    // one click. Setting a date asks first, because it can hide a lot at once;
    // clearing it doesn't, since it only brings findings back.
    import DateInput from "#ui/components/DateInput.svelte";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {problems} from "#lib/stores/problems.svelte.js";

    /** The form's state: shut, choosing a date, or confirming one. */
    let stage = $state<"idle" | "choose" | "confirm">("idle");
    let draft = $state("");
    let failure = $state<string | null>(null);
    let saving = $state(false);

    const through = $derived(problems.hidden.through);
    const closedThrough = $derived(problems.hidden.closedThrough);
    const validDraft = $derived(/^\d{4}-\d{2}-\d{2}$/.test(draft));

    function choose(): void {
        failure = null;
        draft = through ?? "";
        stage = "choose";
    }

    function useClosingDate(): void {
        if (closedThrough === null) return;
        draft = closedThrough;
        stage = "confirm";
    }

    function cancel(): void {
        stage = "idle";
        failure = null;
    }

    async function save(date: string | null): Promise<void> {
        saving = true;
        failure = null;
        const result = await editing.write((api) => api.ignoreProblemsThrough(date));
        saving = false;
        if (result.ok) stage = "idle";
        else failure = result.failure.message;
    }

    /** Escape backs out of the form, one step at a time. */
    function onkeydown(event: KeyboardEvent): void {
        if (event.key !== "Escape" || stage === "idle") return;
        event.stopPropagation();
        if (stage === "confirm") stage = "choose";
        else cancel();
    }

    const focus = (node: HTMLElement): void => node.focus();
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="flex flex-col gap-2 rounded-lg bg-base-100 p-2 text-sm" aria-labelledby="problems-cutoff-title" data-testid="problems-cutoff" {onkeydown}>
    <div class="flex items-baseline justify-between gap-2">
        <h3 id="problems-cutoff-title" class="text-xs font-medium">Ignore problems through</h3>
        <span class="font-mono text-xs text-muted" data-testid="problems-cutoff-value">{through ?? "not set"}</span>
    </div>
    {#if !editing.canEdit}
        <!-- Read-only: the value is shown above, nothing to change. -->
    {:else if stage === "choose"}
        <div class="flex flex-wrap items-center gap-2">
            <DateInput size="xs" class="w-36" bind:value={draft} aria-label="Ignore problems through" {@attach focus} data-testid="problems-cutoff-date" />
            <button type="button" class="btn btn-xs" disabled={!validDraft} onclick={() => (stage = "confirm")} data-testid="problems-cutoff-next">Next</button>
            <button type="button" class="btn btn-ghost btn-xs" onclick={cancel}>Cancel</button>
        </div>
        {#if closedThrough !== null && closedThrough !== through}
            <button type="button" class="btn self-start btn-ghost btn-xs" onclick={useClosingDate} data-testid="problems-cutoff-closed">
                Use closing date ({closedThrough})
            </button>
        {/if}
    {:else if stage === "confirm"}
        <p class="text-xs" data-testid="problems-cutoff-confirm">
            Hide every warning and note on entries dated on or before <span class="font-mono">{draft}</span>? Errors still show. Saved in ledgeline.toml.
        </p>
        <div class="flex gap-2">
            <button
                type="button"
                class="btn btn-primary btn-xs"
                disabled={saving}
                onclick={() => void save(draft)}
                {@attach focus}
                data-testid="problems-cutoff-save"
            >
                Hide them
            </button>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (stage = "choose")}>Back</button>
        </div>
    {:else}
        <div class="flex flex-wrap gap-2">
            <button type="button" class="btn btn-xs" onclick={choose} data-testid="problems-cutoff-set">{through === null ? "Set…" : "Change…"}</button>
            {#if closedThrough !== null && closedThrough !== through}
                <button type="button" class="btn btn-ghost btn-xs" onclick={useClosingDate} data-testid="problems-cutoff-closed">
                    Use closing date ({closedThrough})
                </button>
            {/if}
            {#if through !== null}
                <button type="button" class="btn btn-ghost btn-xs" disabled={saving} onclick={() => void save(null)} data-testid="problems-cutoff-clear">
                    Clear
                </button>
            {/if}
        </div>
    {/if}
    {#if failure !== null}
        <span class="text-xs text-error-text" role="alert">{failure}</span>
    {/if}
</section>
