<script lang="ts">
    // Two swipe cards side by side, for SwipeCard's component test: one open at a time.
    import SwipeCard from "#ui/components/swipe/SwipeCard.svelte";
    import type {SwipeAction} from "#ui/components/swipe/swipe.js";

    let {
        cards,
        enabled = true,
    }: {
        cards: {id: string; leading: SwipeAction | null; trailing: SwipeAction[]; onLongPress?: () => void; onTap?: () => void}[];
        enabled?: boolean;
    } = $props();
</script>

{#each cards as card (card.id)}
    <SwipeCard id={card.id} {enabled} leading={card.leading} trailing={card.trailing} onLongPress={card.onLongPress}>
        <button type="button" data-testid="card-{card.id}" onclick={() => card.onTap?.()}>{card.id}</button>
    </SwipeCard>
{/each}
