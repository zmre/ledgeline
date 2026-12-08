<!-- A tracker's ring toward its period goal (plan 57 §6, Today). One series,
     so no legend: the card's text says the numbers, and "done" is a word and
     a check mark beside the colour, never the colour alone. -->
<script lang="ts">
    let {fraction, done, label}: {fraction: number | null; done: boolean; label: string} = $props();

    const SIZE = 56;
    const STROKE = 6;
    const R = (SIZE - STROKE) / 2;
    const CIRCUMFERENCE = 2 * Math.PI * R;
    const dash = $derived(fraction === null ? 0 : CIRCUMFERENCE * fraction);
</script>

<svg width={SIZE} height={SIZE} viewBox="0 0 {SIZE} {SIZE}" role="img" aria-label={label} class="shrink-0">
    <title>{label}</title>
    <circle cx={SIZE / 2} cy={SIZE / 2} r={R} fill="none" class="stroke-base-300" stroke-width={STROKE} />
    {#if fraction !== null && fraction > 0}
        <circle
            cx={SIZE / 2}
            cy={SIZE / 2}
            r={R}
            fill="none"
            class={done ? "stroke-success" : "stroke-primary"}
            stroke-width={STROKE}
            stroke-linecap="round"
            stroke-dasharray="{dash} {CIRCUMFERENCE}"
            transform="rotate(-90 {SIZE / 2} {SIZE / 2})"
        />
    {/if}
    <text x="50%" y="50%" dominant-baseline="central" text-anchor="middle" class="fill-base-content text-xs tabular-nums">
        {done ? "✓" : fraction === null ? "" : `${Math.round(fraction * 100)}%`}
    </text>
</svg>
