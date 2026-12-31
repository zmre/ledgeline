<script lang="ts">
    // Settings → Account Aliases: keep an earlier import's names on the accounts
    // they stand for (an `original:` tag) instead of in alias lines.
    //
    // Two presses. The first asks the engine what would move and what has to
    // stay, and shows it; nothing is written until the second.
    import {aliasStore} from "../aliasStore.svelte";
    import type {AliasMove} from "../importTypes";
    import {createRevealArm, reveal} from "#ui/ui/reveal.js";

    let {disabled}: {disabled: boolean} = $props();

    let plan = $state.raw<AliasMove | null>(null);
    let done = $state<number | null>(null);
    let error = $state<string | null>(null);
    const arm = createRevealArm();

    const names = (count: number): string => (count === 1 ? "1 name" : `${count} names`);

    async function run(write: boolean): Promise<void> {
        arm.arm();
        error = null;
        done = null;
        const result = await aliasStore.keepOnAccounts(write);
        if (!result.ok) {
            error = result.failure.message;
            return;
        }
        plan = write ? null : result.move;
        done = write ? result.move.moved.length : null;
    }
</script>

<div class="flex flex-col gap-2">
    <button type="button" class="btn w-fit btn-sm" disabled={disabled || aliasStore.saving} onclick={() => run(false)} data-testid="imports-alias-move">
        Keep these names on the accounts instead
    </button>
    <p class="max-w-3xl text-xs text-muted">
        An account can remember what an imported file calls it, in a note on the account. That does the same for a Quicken, QuickBooks or other whole-book
        import, and never renames anything in your journal.
    </p>

    {#if plan !== null}
        <div
            class="flex flex-col gap-3 rounded-box border border-base-content/10 p-3 text-sm"
            use:reveal={{arm, key: plan}}
            data-testid="imports-alias-move-plan"
        >
            {#if plan.moved.length > 0}
                <p>{names(plan.moved.length)} would move onto {plan.moved.length === 1 ? "its account" : "their accounts"}:</p>
                <ul class="flex max-h-64 flex-col gap-1 overflow-y-auto" data-testid="imports-alias-move-moved">
                    {#each plan.moved as alias (alias)}
                        <li class="font-mono text-xs break-all">{alias.name} → {alias.account}</li>
                    {/each}
                </ul>
            {:else}
                <p>None of these can move.</p>
            {/if}
            {#if plan.kept.length > 0}
                <p>{names(plan.kept.length)} would stay as {plan.kept.length === 1 ? "an alias" : "aliases"}:</p>
                <ul class="flex max-h-64 flex-col gap-1 overflow-y-auto" data-testid="imports-alias-move-kept">
                    {#each plan.kept as alias (alias)}
                        <li class="text-xs"><code class="break-all">{alias.name}</code>: {alias.message}</li>
                    {/each}
                </ul>
            {/if}
            <div class="flex flex-wrap gap-2">
                {#if plan.moved.length > 0}
                    <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        disabled={disabled || aliasStore.saving}
                        onclick={() => run(true)}
                        data-testid="imports-alias-move-confirm"
                    >
                        Move {names(plan.moved.length)}
                    </button>
                {/if}
                <button type="button" class="btn btn-ghost btn-sm" onclick={() => (plan = null)}>{plan.moved.length > 0 ? "Cancel" : "Close"}</button>
            </div>
        </div>
    {/if}
    {#if done !== null}
        <p class="text-sm" role="status" use:reveal={{arm, key: done}} data-testid="imports-alias-move-done">
            {done === 1 ? "1 name is" : `${done} names are`} now kept on {done === 1 ? "its account" : "their accounts"}.
        </p>
    {/if}
    {#if error !== null}
        <div class="alert items-start rounded-box py-2 text-sm alert-error" role="alert" use:reveal={{arm, key: error}} data-testid="imports-alias-move-error">
            <span>{error}</span>
        </div>
    {/if}
</div>
