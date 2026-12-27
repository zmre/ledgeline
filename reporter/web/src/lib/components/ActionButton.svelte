<!-- A button for a registered action (lib/keys/actions.ts): its label and
     tooltip (with the key) come from the registry, and it runs whatever the
     mounted handler does. Every toolbar and menu button in the SPA is one of
     these, which is what the keymap contract test checks. -->
<script lang="ts">
    import type {Snippet} from "svelte";
    import {formatKeys} from "#ui/keys/chord.js";
    import {hint, keyHintsShown} from "#ui/keys/hint.svelte.js";
    import {actionDef, type ActionId} from "#lib/keys/actions.js";
    import {handlerFor, runAction} from "#lib/keys/registry.svelte.js";

    let {
        action,
        class: className = "btn btn-sm",
        pressed,
        role,
        menuOpen,
        showKeys = false,
        hintKeys,
        hintNote,
        children,
    }: {
        action: ActionId;
        class?: string;
        pressed?: boolean;
        /** `menuitem` for one in a menu. */
        role?: "menuitem";
        /** The button opens a menu; whether it is open. */
        menuOpen?: boolean;
        /** Show the key on the button too, right-aligned (menus, the view switcher). */
        showKeys?: boolean;
        /** A key to hint that isn't the action's own (the view buttons hint `v`, which cycles them). */
        hintKeys?: string;
        /** What the hinted key does, when it isn't exactly this action ("cycles the views"). */
        hintNote?: string;
        children?: Snippet;
    } = $props();

    const def = $derived(actionDef(action));
    const written = $derived(hintKeys ?? def.keys[0]);
    const keys = $derived(
        written === undefined
            ? null
            : formatKeys(written)
                  .map((t) => t.text)
                  .join(" ")
    );
    const title = $derived(keys === null ? def.label : hint(def.label, hintNote === undefined ? keys : `${keys} ${hintNote}`));
    const handler = $derived(handlerFor(action));
    const enabled = $derived(handler !== undefined && (handler.enabled?.() ?? true));
</script>

<button
    type="button"
    class={className}
    data-action={action}
    {title}
    {role}
    aria-pressed={pressed}
    aria-haspopup={menuOpen === undefined ? undefined : "menu"}
    aria-expanded={menuOpen}
    disabled={!enabled}
    onclick={() => runAction(action)}
>
    {#if children}{@render children()}{:else}{def.label}{/if}
    {#if showKeys && keys !== null && keyHintsShown()}<kbd class="ml-auto kbd kbd-xs font-normal opacity-70" aria-hidden="true">{keys}</kbd>{/if}
</button>
