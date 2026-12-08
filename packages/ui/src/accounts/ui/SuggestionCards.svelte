<!-- At most three suggestion cards, best first. Each names the tag it writes
     and why; the first one's button carries `a` (T1's carries `T`). -->
<script lang="ts">
    import {tagText} from "../model";
    import type {Suggestion} from "../suggestions";
    import Kbd from "./Kbd.svelte";

    let {
        suggestions,
        disabled,
        onApply,
        onDismiss,
    }: {
        suggestions: readonly Suggestion[];
        disabled: boolean;
        /** `value` is the choice picked, for T3's two buttons. */
        onApply: (suggestion: Suggestion, value?: string) => void;
        onDismiss: (suggestion: Suggestion) => void;
    } = $props();
</script>

{#if suggestions.length > 0}
    <section class="flex flex-col gap-2" aria-label="Suggestions" data-testid="accounts-suggestions">
        {#each suggestions as suggestion, i (suggestion.rule)}
            <div
                class="flex flex-col gap-2 rounded-box border p-2 text-sm {suggestion.primary ? 'border-primary/50 bg-primary/5' : 'border-base-content/10'}"
                data-testid="accounts-suggestion"
                data-rule={suggestion.rule}
            >
                <div class="flex flex-col gap-1">
                    <div class="font-medium">
                        {suggestion.title}
                        {#if suggestion.choices.length === 0}<code class="text-xs text-muted">
                                {tagText({name: suggestion.tag, value: suggestion.value})}
                            </code>{/if}
                    </div>
                    <p class="text-xs text-muted">{suggestion.reason}</p>
                    {#if suggestion.target !== null}
                        <p class="text-xs">Writes to <code>{suggestion.target}</code>, inherited here.</p>
                    {/if}
                </div>
                <div class="flex flex-wrap items-center gap-1">
                    {#if suggestion.choices.length > 0}
                        {#each suggestion.choices as choice (choice)}
                            <button type="button" class="btn btn-xs" {disabled} onclick={() => onApply(suggestion, choice)}>
                                {choice === "up" ? "Up" : choice === "down" ? "Down" : choice}
                            </button>
                        {/each}
                    {:else}
                        <button
                            type="button"
                            class="btn btn-xs {suggestion.primary || i === 0 ? 'btn-primary' : ''}"
                            {disabled}
                            onclick={() => onApply(suggestion)}
                            data-testid="accounts-suggestion-apply"
                        >
                            {suggestion.primary ? suggestion.title : "Apply"}
                            {#if suggestion.primary}<Kbd keys="T" />{:else if i === 0}<Kbd keys="a" />{/if}
                        </button>
                    {/if}
                    <button type="button" class="btn btn-ghost btn-xs" onclick={() => onDismiss(suggestion)} data-testid="accounts-suggestion-dismiss">
                        Not now
                    </button>
                </div>
            </div>
        {/each}
    </section>
{/if}
