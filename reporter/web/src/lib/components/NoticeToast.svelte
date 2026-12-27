<!-- The corner toast: what is running (`app.busy`) and the last thing said
     (`app.say`). News goes after a few seconds; an error stays until it is
     dismissed or something newer is said. -->
<script lang="ts">
    import {app} from "#lib/app.svelte.js";

    const SHOW_MS = 5000;

    $effect(() => {
        if (app.notice === null || app.notice.kind === "error") return;
        const timer = setTimeout(() => (app.notice = null), SHOW_MS);
        return () => clearTimeout(timer);
    });
</script>

{#if app.notice !== null || app.busy !== null}
    <div class="toast toast-end" role="status" data-testid="notice">
        {#if app.busy !== null}<div class="alert">{app.busy}</div>{/if}
        {#if app.notice?.kind === "error"}
            <div class="alert max-w-md alert-error" role="alert">
                <span class="break-words whitespace-normal">{app.notice.text}</span>
                <button type="button" class="btn btn-square btn-ghost btn-xs" data-control aria-label="Dismiss" onclick={() => (app.notice = null)}>×</button>
            </div>
        {:else if app.notice !== null}
            <div class="alert alert-info">{app.notice.text}</div>
        {/if}
    </div>
{/if}
