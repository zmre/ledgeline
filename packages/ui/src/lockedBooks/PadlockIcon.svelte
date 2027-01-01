<!-- A padlock, closed or `open`. Decoration: whatever it is on has the words. -->
<script lang="ts">
    let {open = false, class: className = "h-4 w-4"}: {open?: boolean; class?: string} = $props();
</script>

<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class={className} aria-hidden="true">
    <rect x="4" y="11" width="16" height="10" rx="2" />
    <path d={open ? "M8 11V7a4 4 0 0 1 7.6-1.7" : "M8 11V7a4 4 0 0 1 8 0v4"} />
</svg>
