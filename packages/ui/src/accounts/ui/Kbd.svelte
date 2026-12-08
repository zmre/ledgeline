<!-- A key hint beside a button: the platform's spelling of `keys`, shown
     only where a keyboard is likely (`keyHintsShown`, plan 42). -->
<script lang="ts">
    import {formatKeys} from "#ui/keys/chord.js";
    import {keyHintsShown} from "#ui/keys/hint.svelte.js";

    let {keys}: {keys: string} = $props();
</script>

{#if keyHintsShown()}
    <span class="inline-flex gap-0.5" aria-hidden="true">
        {#each formatKeys(keys) as token, i (i)}<kbd class="kbd kbd-xs">{token.text}</kbd>{/each}
    </span>
{/if}
