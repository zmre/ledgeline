<!-- The summary's twelve-month sparkline: quiet, no axes. A line for a
     balance, bars from zero for a flow. -->
<script lang="ts">
    let {values, kind}: {values: readonly number[]; kind: "line" | "bar"} = $props();

    const W = 112;
    const H = 28;
    const PAD = 2;

    const shape = $derived.by(() => {
        const max = kind === "line" ? Math.max(...values) : Math.max(0, ...values);
        const min = kind === "line" ? Math.min(...values) : Math.min(0, ...values);
        const span = max - min || 1;
        const y = (v: number): number => H - PAD - ((v - min) / span) * (H - PAD * 2);
        if (kind === "bar") {
            const bw = (W - PAD * 2) / values.length;
            // Bars grow from zero, so a month that nets below it hangs down.
            const zero = y(0);
            return {
                bars: values.map((v, i) => ({
                    x: PAD + i * bw + 1,
                    y: Math.min(y(v), zero),
                    w: Math.max(1, bw - 2),
                    h: Math.max(1, Math.abs(y(v) - zero)),
                    last: i === values.length - 1,
                })),
                path: "",
                end: null,
            };
        }
        const step = (W - PAD * 2) / Math.max(1, values.length - 1);
        const points = values.map((v, i) => [PAD + i * step, y(v)] as const);
        const last = points[points.length - 1] ?? null;
        return {bars: [], path: points.map(([px, py], i) => `${i === 0 ? "M" : "L"}${px.toFixed(1)} ${py.toFixed(1)}`).join(" "), end: last};
    });
</script>

{#if values.length > 0}
    <svg class="shrink-0" viewBox="0 0 {W} {H}" width={W} height={H} role="img" aria-label="Last {values.length} months">
        {#if kind === "bar"}
            {#each shape.bars as bar, i (i)}
                <rect
                    x={bar.x.toFixed(1)}
                    y={bar.y.toFixed(1)}
                    width={bar.w.toFixed(1)}
                    height={bar.h.toFixed(1)}
                    rx="1"
                    class={bar.last ? "fill-primary" : "fill-base-content/30"}
                />
            {/each}
        {:else}
            <path d={shape.path} class="fill-none stroke-primary" stroke-width="1.5" />
            {#if shape.end !== null}<circle cx={shape.end[0].toFixed(1)} cy={shape.end[1].toFixed(1)} r="2.5" class="fill-primary" />{/if}
        {/if}
    </svg>
{/if}
