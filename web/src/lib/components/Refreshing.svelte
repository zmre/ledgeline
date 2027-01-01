<!-- Figures that stay on screen while newer ones load. Blanking them would
     flash the page at every change, but they answer an older question, under
     controls and a filter line that already name the new one. So they are
     dimmed and marked busy, and never pass for the answer. -->
<script lang="ts">
    import type {Snippet} from "svelte";
    import type {HTMLAttributes} from "svelte/elements";

    let {busy, class: classes, children, ...rest}: {busy: boolean; children: Snippet} & HTMLAttributes<HTMLDivElement> = $props();
</script>

<div {...rest} class={[classes, "transition-opacity duration-200 motion-reduce:transition-none", busy && "opacity-60"]} aria-busy={busy}>
    {@render children()}
</div>
