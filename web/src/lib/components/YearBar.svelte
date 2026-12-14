<!-- A year heading above a run of rows in a date-sorted list (`yearRuns` in
     `format/dates.ts`), so the rows can keep short "Nov 17" dates. Sticky, so
     the year stays in view while its rows scroll under it. -->
<script lang="ts">
    let {year}: {year: string} = $props();
</script>

<div
    class="sticky top-0 z-10 border-b border-base-content/10 bg-base-100/95 px-1 py-0.5 text-xs font-semibold tracking-wide text-muted tabular-nums backdrop-blur-sm"
    role="heading"
    aria-level="4"
    data-testid="year-bar"
>
    {year}
</div>
