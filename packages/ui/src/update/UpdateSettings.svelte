<!-- Settings' update-check controls (plan 53 WP4, U14), shared by Ledgeline's
     General tab and the invoicer's settings screen: the startup toggle (on or
     off; "ask" shows as off), Check now with its result inline, and what the
     check sends. Check now works with the toggle off: pressing it is consent
     for that one request (U2). The host hides this when the engine cannot
     check at all (`checker.available`). -->
<script lang="ts">
    import type {UpdateChecker} from "./checker.svelte.js";

    let {checker}: {checker: UpdateChecker} = $props();

    const outcome = $derived(checker.outcome);
</script>

<div class="flex flex-col gap-3" data-testid="update-settings">
    <label class="flex cursor-pointer items-center gap-3">
        <input
            type="checkbox"
            class="toggle toggle-primary"
            checked={checker.pref === "on"}
            onchange={(e) => void checker.setEnabled(e.currentTarget.checked)}
            data-testid="update-check-toggle"
        />
        <span>Check for newer versions on startup</span>
    </label>
    <div class="flex flex-wrap items-center gap-3">
        <button type="button" class="btn btn-sm" disabled={checker.checking} onclick={() => void checker.check(true)} data-testid="update-check-now">
            {#if checker.checking}<span class="loading loading-xs loading-spinner"></span>{/if}
            Check now
        </button>
        <span class="text-sm" role="status" data-testid="update-check-result">
            {#if outcome === null}
                <!-- Nothing asked yet. -->
            {:else if outcome.kind === "error"}
                <span class="text-error-text">{outcome.message}</span>
            {:else if outcome.status.state === "available" && outcome.status.url !== null}
                {outcome.status.latest} is available —
                <a class="link" href={outcome.status.url} target="_blank" rel="noopener noreferrer external">Open download page ↗</a>
            {:else if outcome.status.state === "upToDate"}
                You're up to date ({outcome.status.current}).
            {:else if outcome.status.state === "failed"}
                <span class="text-error-text">{outcome.status.error ?? "The check failed."}</span>
            {:else if outcome.status.state === "unavailable"}
                This copy of {checker.appName} doesn't check for updates.
            {:else}
                Still checking…
            {/if}
        </span>
    </div>
    <p class="text-sm text-muted">
        {checker.appName} asks GitHub for the latest version number. Nothing about you or your books is sent. It never downloads or installs anything itself.
    </p>
</div>
