<!-- A small outline icon (24 × 24, the stroke in currentColor) for the
     options bars. Decorative: the button around it carries the label. -->
<script lang="ts">
    export type IconName = "sidebar" | "plus" | "blocks" | "chevron-down" | "chevron-up" | "folder" | "share";

    let {name, class: className = "size-4"}: {name: IconName; class?: string} = $props();

    const PATHS: Record<IconName, string[]> = {
        sidebar: ["M4 4h16a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1Z", "M9 4v16"],
        plus: ["M12 5v14", "M5 12h14"],
        blocks: ["M4 4h6v6H4z", "M14 4h6v6h-6z", "M4 14h6v6H4z", "M14 14h6v6h-6z"],
        "chevron-down": ["m6 9 6 6 6-6"],
        "chevron-up": ["m6 15 6-6 6 6"],
        folder: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z"],
        share: ["M12 15V3", "m8 7 4-4 4 4", "M5 12v7a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-7"],
    };
</script>

<svg
    xmlns="http://www.w3.org/2000/svg"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    class={className}
    aria-hidden="true"
>
    {#each PATHS[name] as d (d)}<path {d} />{/each}
</svg>
