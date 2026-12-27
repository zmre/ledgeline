<!-- The panel of a button's drop-down menu: the first item takes the focus,
     ↑/↓, Home and End move along the items, Enter or Space picks one and
     Escape (typed here or in the report) closes it. The wrapper around the
     button and this panel has `use:dismissible`, which closes it on a click
     elsewhere and gives the focus back. Its items are `role="menuitem"`. -->
<script lang="ts">
    import {onMount, tick, untrack, type Snippet} from "svelte";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";

    let {
        id,
        label,
        class: className = "",
        onClose,
        children,
    }: {
        id: string;
        label: string;
        class?: string;
        /** Close it: a pick, Escape or Tab. */
        onClose: () => void;
        children: Snippet;
    } = $props();

    let root = $state<HTMLElement | null>(null);

    /** Focus the item `next(current, count)` says, wrapping; `current` is -1 when none has the focus. */
    function go(next: (at: number, count: number) => number): void {
        const items = [...(root?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [])];
        if (items.length === 0) return;
        const to = next(items.indexOf(document.activeElement as HTMLElement), items.length);
        items[(to + items.length) % items.length].focus();
    }

    // After `dismissible` has noted what to give the focus back to.
    onMount(() => void tick().then(() => go(() => 0)));

    const pick = (): void => void activateFocused();
    registerKeys({
        id: untrack(() => id),
        priority: PRIORITY.transient,
        bindings: [
            {keys: "ArrowDown", label: "Next item", group: "Global", help: false, run: () => go((at) => at + 1)},
            {keys: "ArrowUp", label: "Previous item", group: "Global", help: false, run: () => go((at) => (at < 0 ? -1 : at - 1))},
            {keys: "Home", label: "First item", group: "Global", help: false, run: () => go(() => 0)},
            {keys: "End", label: "Last item", group: "Global", help: false, run: () => go(() => -1)},
            {keys: "Enter", label: "Pick the item", group: "Global", help: false, run: pick},
            {keys: " ", label: "Pick the item", group: "Global", help: false, run: pick},
            {keys: "Escape", label: "Close the menu", group: "Global", help: false, run: () => onClose()},
        ],
    });
</script>

<!-- A pick closes the menu (each item is a button, which has the keys). -->
<div
    bind:this={root}
    class="absolute right-0 z-20 mt-1 flex flex-col gap-0.5 rounded-box border border-base-300 bg-base-100 p-1 shadow {className}"
    role="menu"
    aria-label={label}
    tabindex="-1"
    data-testid={id}
    onclick={onClose}
    onkeydown={(event) => {
        if (event.key === "Tab") onClose();
    }}
>
    {@render children()}
</div>
