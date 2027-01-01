<script lang="ts">
    // "Always do this for Blue Bottle": the rule a quick edit makes, in the
    // review card's own rule builder, over the journal. The entry was already
    // changed; this only adds the rule, so the next import does the same.
    import {untrack} from "svelte";
    import type {RuleSpec} from "#lib/imports/reviewTypes.js";
    import RuleBody from "#lib/review/ui/RuleBody.svelte";
    import RuleFilePicker from "#lib/review/ui/RuleFilePicker.svelte";
    import {lastChange} from "#lib/stores/lastChange.svelte.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
    import {payeeName, type RuleDraft} from "./followUps.svelte";

    let {draft, onClose}: {draft: RuleDraft; onClose: () => void} = $props();

    // One dialog, one draft: read once, because closing takes the draft away
    // while the rule's save is still finishing.
    const {item, change, choice, offers} = untrack(() => draft);
    let picked = $state(choice.recommended);
    const source = $derived(picked === null ? null : choice.source(picked));
    let body = $state<{currentRule(): RuleSpec | null} | null>(null);
    let saving = $state(false);
    let error = $state<string | null>(null);

    async function save(event: SubmitEvent): Promise<void> {
        event.preventDefault();
        if (saving) return;
        const rule = body?.currentRule() ?? null;
        if (source === null || rule === null) {
            error = source === null ? "choose a rules file for it first." : "give it a pattern and something to set.";
            return;
        }
        error = null;
        saving = true;
        const result = await source.save(rule);
        saving = false;
        if (!result.ok) {
            error = result.failure.message;
            return;
        }
        onClose();
        lastChange.say(`Rule added to ${source.rulesLabel}`, offers);
    }

    // Filled in when it opens, so there is something to lose from the start.
    $effect(() => holdUnsaved({what: "the rule", dirty: () => true}));

    registerKeys({
        id: "journal-rule",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: "Escape", label: "Close without a rule", group: "Journal", run: () => onClose()}],
    });

    /** Escape in the pattern closes too: the keymap leaves keys in a field to the field. */
    function onKeydown(event: KeyboardEvent): void {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        onClose();
    }

    /** What to focus first: with a file already chosen, Enter is all that is left to press. */
    const initial = untrack(() => picked) === null ? "select" : "[type='submit']";
</script>

<div
    class="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-base-300/60 p-4 pt-[10vh]"
    role="presentation"
    use:dismissible={{onDismiss: () => onClose(), trap: true, initial}}
>
    <div class="w-full max-w-2xl" role="dialog" aria-modal="true" aria-label="Always do this" tabindex="-1" onkeydown={onKeydown}>
        <form class="flex w-full flex-col rounded-box bg-base-100 shadow-xl" onsubmit={save} data-testid="journal-rule">
            <header class="flex flex-col gap-1 p-4 pb-3">
                <h2 class="text-base font-semibold">Always do this for {payeeName(item, change)}</h2>
                <p class="text-xs text-muted">The next import will make this change by itself. Transactions already in the journal stay as they are.</p>
            </header>
            <div class="px-4 pb-3">
                <RuleFilePicker {choice} {picked} onPick={(rulesId) => (picked = rulesId)} disabled={saving} />
            </div>
            <div class="mx-4 rounded-box border border-base-300">
                {#key picked}
                    <RuleBody bind:this={body} {source} {item} original={item.txn} {change} on {error} busy={saving} />
                {/key}
            </div>
            <footer class="flex items-center justify-end gap-2 p-4">
                <button type="button" class="btn btn-ghost btn-sm" onclick={() => onClose()}>Cancel</button>
                <button type="submit" class="btn btn-primary btn-sm" disabled={saving} data-testid="journal-rule-save">
                    {saving ? "Saving…" : "Add rule"} <kbd class="font-sans opacity-80" aria-hidden="true">↵</kbd>
                </button>
            </footer>
        </form>
    </div>
</div>
