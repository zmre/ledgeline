<!-- A stand-in for `#lib/matching/ui/ImportMatches` that only shows the
     `since` scope it was handed — for testing what an import result passes
     it without a matches engine behind it. Mock the component with this in a
     test file of its own: `vi.mock` replaces it for the whole file. -->
<script lang="ts">
    let {since}: {since: string | null} = $props();
</script>

<span data-testid="import-matches-since">{since ?? "whole journal"}</span>
