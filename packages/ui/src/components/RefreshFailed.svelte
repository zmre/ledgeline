<!-- "Couldn't refresh: … Retry" — for a screen that still shows an older
     answer after a live reload failed. Without it the figures on screen read
     as current while the console holds the only trace of the failure. -->
<script lang="ts">
    let {
        error,
        onRetry,
        testid = "refresh-failed",
    }: {
        /** The failed refresh, or null for nothing to show. */
        error: Error | null;
        onRetry: () => void;
        testid?: string;
    } = $props();
</script>

{#if error !== null}
    <div role="status" class="alert flex flex-wrap items-center gap-2 alert-soft px-3 py-2 text-sm alert-warning" data-testid={testid}>
        <span>Couldn't refresh: {error.message}. What's shown may be out of date.</span>
        <button type="button" class="btn btn-xs" onclick={onRetry}>Retry</button>
    </div>
{/if}
