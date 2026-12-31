<!-- Ledgeline Reporter's page in the manual: what it is and where to get it. -->
<script lang="ts">
    import type {Snippet} from "svelte";

    let {children}: {children: Snippet} = $props();

    const DOCS = "https://zmre.github.io/ledgeline/reporter/";
</script>

<a class="link whitespace-nowrap" href={DOCS} target="_blank" rel="noopener noreferrer" data-testid="custom-get-reporter">{@render children()}</a>
