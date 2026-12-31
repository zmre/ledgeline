<script lang="ts">
    // An entry of a file beside the one of the journal that it looks like.
    import type {SimilarEntry} from "../importTypes";

    let {
        entry,
        muted = false,
    }: {
        entry: SimilarEntry;
        /** The file's isn't added. */
        muted?: boolean;
    } = $props();
</script>

{#snippet side(label: string, shown: Pick<SimilarEntry, "date" | "description" | "amount">, faint: boolean)}
    <span class={["flex min-w-0 grow basis-64 items-baseline gap-2", faint && "text-muted"]}>
        <span class="w-14 shrink-0 text-xs text-muted">{label}</span>
        <span class="shrink-0 tabular-nums">{shown.date}</span>
        <span class="min-w-0 grow [overflow-wrap:anywhere]">{shown.description}</span>
        <span class="shrink-0 tabular-nums">{shown.amount}</span>
    </span>
{/snippet}

<span class="flex flex-wrap gap-x-6 gap-y-1">
    {@render side("In the file", entry, muted)}
    {@render side("Yours", entry.existing, false)}
</span>
