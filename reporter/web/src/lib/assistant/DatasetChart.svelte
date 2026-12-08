<!-- A dataset as a chart in Reporter's assistant results (plan 57 phase 8).
     Reporter has no chart library in its SPA (reports are drawn by the
     engine), so this is a plain SVG: bars for every kind but line and area,
     which are lines. Numbers are the engine's exact quantities as
     `chartData` gives them; colours are the theme's chart slots. A pie or a
     waterfall shows as bars, each labelled. -->
<script lang="ts">
    import type {ChartViewProps} from "#ui/assistant/results/data.js";

    let {kind, rows, series, container = $bindable(null)}: ChartViewProps = $props();

    const WIDTH = 640;
    const HEIGHT = 260;
    const PAD = {left: 8, right: 8, top: 12, bottom: 28};
    const COLORS = ["var(--color-primary)", "var(--color-secondary)", "var(--color-accent)", "var(--color-info)", "var(--color-warning)"];

    const lines = $derived(kind === "line" || kind === "area");
    const values = $derived(rows.flatMap((r) => series.map((s) => r.values[s.key] ?? 0)));
    const max = $derived(Math.max(0, ...values));
    const min = $derived(Math.min(0, ...values));
    const span = $derived(max - min || 1);
    const plotW = WIDTH - PAD.left - PAD.right;
    const plotH = HEIGHT - PAD.top - PAD.bottom;
    const y = (v: number): number => PAD.top + ((max - v) / span) * plotH;
    const band = $derived(rows.length === 0 ? plotW : plotW / rows.length);
    const barW = $derived(Math.max(1, (band * 0.8) / Math.max(1, series.length)));
    const xMid = (i: number): number => PAD.left + band * i + band / 2;
    const path = (key: string): string => rows.map((r, i) => `${i === 0 ? "M" : "L"}${xMid(i).toFixed(1)},${y(r.values[key] ?? 0).toFixed(1)}`).join(" ");
</script>

<div bind:this={container} data-testid="dataset-chart" data-kind={kind}>
    <svg viewBox="0 0 {WIDTH} {HEIGHT}" class="w-full" role="img" aria-label="{kind} chart of {series.map((s) => s.key).join(', ')}">
        <line x1={PAD.left} x2={WIDTH - PAD.right} y1={y(0)} y2={y(0)} stroke="currentColor" stroke-opacity="0.3" />
        {#each series as s, si (s.key)}
            {#if lines}
                <path d={path(s.key)} fill="none" stroke={COLORS[si % COLORS.length]} stroke-width="2" />
            {:else}
                {#each rows as r, i (i)}
                    {@const v = r.values[s.key] ?? 0}
                    <rect
                        x={PAD.left + band * i + band * 0.1 + barW * si}
                        y={Math.min(y(v), y(0))}
                        width={barW}
                        height={Math.max(1, Math.abs(y(v) - y(0)))}
                        fill={COLORS[si % COLORS.length]}
                    >
                        <title>{r.x}: {s.key} {v}</title>
                    </rect>
                {/each}
            {/if}
        {/each}
        {#each rows as r, i (i)}
            {#if rows.length <= 24 || i % Math.ceil(rows.length / 12) === 0}
                <text x={xMid(i)} y={HEIGHT - 8} font-size="11" text-anchor="middle" fill="currentColor" fill-opacity="0.7">{r.x}</text>
            {/if}
        {/each}
    </svg>
    {#if series.length > 1}
        <ul class="flex flex-wrap gap-3 text-xs">
            {#each series as s, si (s.key)}
                <li class="flex items-center gap-1">
                    <span class="inline-block size-3 rounded-sm" style:background={COLORS[si % COLORS.length]}></span>{s.key}
                </li>
            {/each}
        </ul>
    {/if}
</div>
