<!-- A button for a registered action (lib/keys/actions.ts): its label and
     tooltip (with the key) come from the registry, and it runs whatever the
     mounted handler does. Every toolbar and menu button in the SPA is one of
     these, which is what the keymap contract test checks. -->
<script lang="ts">
    import type {Snippet} from "svelte";
    import {formatKeys} from "#ui/keys/chord.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {actionDef, type ActionId} from "#lib/keys/actions.js";
    import {handlerFor, runAction} from "#lib/keys/registry.svelte.js";

    let {action, class: className = "btn btn-sm", pressed, children}: {action: ActionId; class?: string; pressed?: boolean; children?: Snippet} = $props();

    const def = $derived(actionDef(action));
    const keys = $derived(
        def.keys[0] === undefined
            ? null
            : formatKeys(def.keys[0])
                  .map((t) => t.text)
                  .join(" ")
    );
    const handler = $derived(handlerFor(action));
    const enabled = $derived(handler !== undefined && (handler.enabled?.() ?? true));
</script>

<button
    type="button"
    class={className}
    data-action={action}
    title={keys === null ? def.label : hint(def.label, keys)}
    aria-pressed={pressed}
    disabled={!enabled}
    onclick={() => runAction(action)}
>
    {#if children}{@render children()}{:else}{def.label}{/if}
</button>
