<!-- A save that met a real change on disk (decisions 2026-12-09): the part
     being edited changed since the editor opened. Reload drops the user's
     edits and opens the file as it is now; Copy my text puts the draft on
     the clipboard first. The panel takes the focus (on Copy, the safe one)
     so the keyboard is already on it. -->
<script lang="ts">
    interface Props {
        message: string;
        onReload: () => void;
        onCopy: () => void;
        testid: string;
    }

    let {message, onReload, onCopy, testid}: Props = $props();
    let copyButton: HTMLButtonElement | undefined = $state();

    $effect(() => {
        copyButton?.focus();
    });
</script>

<div class="flex flex-wrap items-center gap-2 border-b border-base-300 bg-error/10 px-3 py-2 text-sm" role="alert" data-testid={testid}>
    <span class="mr-auto">{message} Reload to see it (your edits go), or copy your text first.</span>
    <button type="button" class="btn btn-xs" data-control data-testid="{testid}-copy" bind:this={copyButton} onclick={onCopy}>Copy my text</button>
    <button type="button" class="btn btn-error btn-xs" data-control data-testid="{testid}-reload" onclick={onReload}>Reload (lose my edits)</button>
</div>
