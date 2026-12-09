<!-- A small schematic of each display type, beside its name in the type
     gallery: the thumbnails draw the block's own data, which for one period
     makes a line a dot and a bar one bar, so the type itself is shown too. -->
<script lang="ts">
    let {kind}: {kind: string} = $props();

    const SHAPES: Record<string, string[]> = {
        table: ["M3 5h18M3 10h18M3 15h18M3 20h18", "M9 5v15"],
        value: ["M7 8h3v10", "M14 8h3a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1Z"],
        valuechange: ["M4 18 10 12l3 3 7-8", "M15 7h5v5"],
        average: ["M4 12h16", "M8 8v8", "M16 8v8", "M12 10v4"],
        top: ["M4 6h16", "M4 12h11", "M4 18h6"],
        bar: ["M5 20V12", "M10 20V6", "M15 20V10", "M20 20V4"],
        line: ["M3 17 8 11l4 3 4-7 5 4"],
        pie: ["M12 3a9 9 0 1 0 9 9h-9Z", "M14 2.5V10h7.5A7.5 7.5 0 0 0 14 2.5Z"],
        actualvsgoal: ["M4 8h12", "M4 16h7", "M18 5v14"],
        streak: ["M5 12h.01", "M10 12h.01", "M15 12h.01", "M20 12h.01"],
        calendar: ["M4 4h4v4H4z", "M10 4h4v4h-4z", "M16 4h4v4h-4z", "M4 10h4v4H4z", "M10 10h4v4h-4z", "M4 16h4v4H4z"],
    };
    const paths = $derived(SHAPES[kind.toLowerCase()] ?? []);
</script>

<svg
    xmlns="http://www.w3.org/2000/svg"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    class="size-3.5 shrink-0 opacity-70"
    aria-hidden="true"
    data-testid="kind-icon-{kind.toLowerCase()}"
>
    {#each paths as d (d)}<path {d} />{/each}
</svg>
