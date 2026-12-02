<!-- A newer release is out (plan 53 U8). Focus starts on Open download page,
     so Enter opens it; Escape and the backdrop are Not now. The link is the
     engine's validated release page, opened as given (U9) through the app's
     usual external-link path: a `target="_blank"` link, which the desktop
     window hands to the browser. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {cargoCommand} from "./update.js";

    let {
        appName,
        current,
        latest,
        url,
        cargo,
        crate,
        onOpen,
        onNotNow,
        onSkip,
    }: {
        appName: string;
        current: string;
        latest: string;
        url: string;
        /** Installed with `cargo install` (U10): say how to update that way too. */
        cargo: boolean;
        crate: string;
        onOpen: () => void;
        onNotNow: () => void;
        onSkip: () => void;
    } = $props();

    registerKeys({id: "update-available", priority: PRIORITY.overlay, modal: true, bindings: []});

    const uid = $props.id();
</script>

<div class="modal-open modal" role="presentation" data-update-dialog>
    <div
        class="modal-box flex max-w-md flex-col gap-3"
        role="dialog"
        aria-modal="true"
        aria-labelledby="{uid}-title"
        data-testid="update-available"
        use:dismissible={{onDismiss: onNotNow, trap: true, initial: "[data-primary]"}}
    >
        <h2 id="{uid}-title" class="text-lg font-semibold">A newer version is out</h2>
        <p class="text-sm" data-testid="update-available-text">
            {appName}
            {latest} is available. You have {current}.
        </p>
        {#if cargo}
            <p class="text-sm" data-testid="update-available-cargo">Installed with cargo? Run <code class="font-mono">{cargoCommand(crate)}</code>.</p>
        {/if}
        <div class="modal-action mt-0 flex-wrap">
            <button type="button" class="btn btn-ghost btn-sm" onclick={onSkip} data-testid="update-available-skip">Skip this version</button>
            <button type="button" class="btn btn-ghost btn-sm" onclick={onNotNow} data-testid="update-available-later">Not now</button>
            <a
                class="btn btn-primary btn-sm"
                href={url}
                target="_blank"
                rel="noopener noreferrer external"
                onclick={onOpen}
                data-primary
                data-testid="update-available-open"
            >
                Open download page ↗
            </a>
        </div>
    </div>
    <button type="button" class="modal-backdrop" aria-label="Not now" onclick={onNotNow} tabindex="-1">close</button>
</div>
