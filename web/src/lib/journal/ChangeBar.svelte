<script lang="ts">
    // What just changed in the journal, with Undo beside it, and what might
    // follow ("Always do this for Blue Bottle"). It floats over the foot of the
    // list for a few seconds, never takes the focus, and every button on it has
    // a key. While the pointer or the focus is on it, it waits; while a row's
    // fields are open it steps aside, since it may lie over them.
    import {editing} from "#lib/stores/editing.svelte.js";
    import {lastChange} from "#lib/stores/lastChange.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {quickEdit} from "./quickEdit.svelte";

    /** How long the bar stays, in milliseconds. */
    const SHOWN_FOR = 8000;

    const notice = $derived(lastChange.notice);
    const aside = $derived(quickEdit.target !== null);
    let hovered = $state(false);
    let focused = $state(false);

    $effect(() => {
        if (notice === null || hovered || focused || aside) return;
        const timer = setTimeout(() => lastChange.clear(), SHOWN_FOR);
        return () => clearTimeout(timer);
    });
    // The bar can go while the pointer is on it, and no leave event follows.
    $effect(() => {
        if (notice === null || aside) hovered = focused = false;
    });

    const offerFor = (keys: string) => notice?.offers.find((offer) => offer.keys === keys);
    /** The offers' keys, for the help sheet as well as the bar. */
    const OFFER_KEYS = [
        {keys: "R", label: "Make a rule from the change just made"},
        {keys: "A", label: "Make the same change to similar transactions"},
    ];

    registerKeys({
        id: "journal-change",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "z", label: "Undo the last change", group: "Journal", enabled: () => editing.canEdit, once: true, run: () => void lastChange.undo()},
            ...OFFER_KEYS.map(({keys, label}) => ({
                keys,
                label,
                group: "Journal" as const,
                enabled: () => offerFor(keys) !== undefined,
                run: () => offerFor(keys)?.run(),
            })),
        ],
    });
</script>

<!-- Always in the page, so a screen reader hears each new message in it. -->
<div class="pointer-events-none fixed inset-x-0 bottom-0 z-30 flex justify-center px-4 pb-[calc(0.75rem+env(safe-area-inset-bottom))]" role="status">
    {#if notice !== null && !aside}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
            class={[
                "pointer-events-auto flex max-w-full flex-wrap items-center gap-x-1 gap-y-1 rounded-box py-1.5 pr-1.5 pl-4 text-sm shadow-lg",
                notice.tone === "problem" ? "bg-error text-error-content" : "bg-neutral text-neutral-content",
            ]}
            data-testid="change-bar"
            onpointerenter={() => (hovered = true)}
            onpointerleave={() => (hovered = false)}
            onfocusin={() => (focused = true)}
            onfocusout={() => (focused = false)}
        >
            <span class="mr-2 min-w-0 break-words" data-testid="change-text">{notice.text}</span>
            {#if notice.undo !== null}
                <button
                    type="button"
                    class="btn gap-1.5 border-0 bg-transparent text-inherit shadow-none btn-sm hover:bg-neutral-content/15"
                    title={notice.undo.what}
                    onclick={() => void lastChange.undo()}
                    data-testid="change-undo"
                >
                    {notice.undone ? "Undo one more" : "Undo"}
                    <kbd class="kbd border-current/30 bg-transparent kbd-xs text-inherit max-md:hidden">z</kbd>
                </button>
            {/if}
            {#each notice.offers as offer (offer.keys)}
                <button
                    type="button"
                    class="btn gap-1.5 border-0 bg-transparent font-normal text-inherit shadow-none btn-sm hover:bg-neutral-content/15"
                    onclick={() => offer.run()}
                    data-testid="change-offer-{offer.keys}"
                >
                    {offer.label}
                    <kbd class="kbd border-current/30 bg-transparent kbd-xs text-inherit max-md:hidden">⇧{offer.keys}</kbd>
                </button>
            {/each}
            <button
                type="button"
                class="btn btn-square border-0 bg-transparent text-inherit opacity-70 shadow-none btn-sm hover:bg-neutral-content/15 hover:opacity-100"
                aria-label="Dismiss"
                onclick={() => lastChange.dismiss()}
            >
                ✕
            </button>
        </div>
    {/if}
</div>
