<script lang="ts">
    // Rename or keep: how a QuickBooks import names accounts. Two radio
    // buttons (arrow keys move between them, as any radio group), and the
    // sentence saying what the picked mode writes and why it was the default.
    // The decision of what to write is the engine's; this only asks for the
    // other mode's preview.
    import type {QbNameMode} from "../importTypes";
    import {modeHelp} from "../qbJournalModel";

    let {
        mode,
        defaultMode,
        disabled = false,
        onMode,
    }: {
        mode: QbNameMode;
        defaultMode: QbNameMode;
        disabled?: boolean;
        onMode: (mode: QbNameMode) => void;
    } = $props();

    const choices: readonly {readonly value: QbNameMode; readonly label: string}[] = [
        {value: "keep", label: "Keep QuickBooks names"},
        {value: "rename", label: "Rename accounts"},
    ];
</script>

<fieldset class="flex flex-col gap-1" data-testid="qb-name-mode">
    <legend class="text-xs font-semibold">Account names</legend>
    <div class="flex flex-wrap gap-4">
        {#each choices as choice (choice.value)}
            <label class="flex cursor-pointer items-center gap-2 text-sm">
                <input
                    type="radio"
                    class="radio radio-sm"
                    name="qb-name-mode"
                    value={choice.value}
                    checked={mode === choice.value}
                    {disabled}
                    onchange={() => onMode(choice.value)}
                    data-testid={`qb-mode-${choice.value}`}
                />
                {choice.label}{#if choice.value === defaultMode}<span class="text-xs text-muted">(suggested)</span>{/if}
            </label>
        {/each}
    </div>
    <p class="text-xs text-muted" data-testid="qb-mode-help">{modeHelp({mode, defaultMode})}</p>
</fieldset>
