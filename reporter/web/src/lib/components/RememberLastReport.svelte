<!-- "Remember the last viewed report": a checkbox saved to the folder's
     `ledgeline.toml` (`[reporter] remember-last-report`). On the empty
     Reports page, so it is plain that nothing will reopen (the default), and
     in Settings → General. -->
<script lang="ts">
    import {app} from "#lib/app.svelte.js";

    let {class: className = ""}: {class?: string} = $props();
</script>

{#if app.folder?.open === true}
    <label class="flex cursor-pointer items-center gap-2 text-sm {className}">
        <input
            type="checkbox"
            class="checkbox checkbox-sm"
            checked={app.rememberLastReport}
            onchange={(e) => void app.setRememberLastReport(e.currentTarget.checked)}
            data-testid="remember-last-report"
        />
        <span>Reopen the last viewed report when this folder opens</span>
    </label>
{/if}
