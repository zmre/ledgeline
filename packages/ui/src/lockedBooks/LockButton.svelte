<!-- The open padlock beside the books' name while protected books are open:
     locks them, as File > Lock Books does. Nothing at all for other books. -->
<script lang="ts">
    import {keysText} from "#ui/keys/chord.js";
    import {LOCK_KEYS} from "./keys.js";
    import PadlockIcon from "./PadlockIcon.svelte";
    import type {LockedBooks} from "./store.svelte.js";

    let {store}: {store: LockedBooks} = $props();

    const keys = keysText(LOCK_KEYS);
</script>

{#if store.canLock}
    <button
        type="button"
        class="btn btn-circle shrink-0 btn-ghost btn-xs"
        title="Lock these books ({keys})"
        aria-label="Lock these books"
        onclick={() => void store.lock()}
        data-testid="lock-books"
    >
        <PadlockIcon open />
    </button>
{/if}
