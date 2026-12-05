<script lang="ts">
    // "Track lots" (plan 55 §5.1, WP6): turn on hledger 2's lot tracking for a
    // commodity, choose its reduction method, or stop. It writes one thing,
    // the `lots:` tag on the commodity's `commodity` directive (adding the
    // directive when the journal has none); that tag is the whole setting.
    //
    // Opened with `T` on a holding (or the lots view's button), seeded with
    // that symbol and its current method, FIFO for a new one. Enter saves,
    // Escape cancels; the method list is a plain `<select>`, so arrow keys and
    // type-ahead pick one.
    import {untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";

    interface Props {
        /** The symbols that can be chosen (the held stocks); the seed is first. */
        commodities: readonly string[];
        /** The symbol to start on. */
        commodity: string;
        /** The method each tracked commodity uses now. */
        methodOf: (commodity: string) => string | null;
        /** hledger's reduction methods, in its order. */
        methods: readonly string[];
        saving: boolean;
        error: string | null;
        /** `null` stops tracking (removes the tag). */
        onSave: (commodity: string, method: string | null) => void;
        onCancel: () => void;
    }

    const {commodities, commodity, methodOf, methods, saving, error, onSave, onCancel}: Props = $props();

    let chosen = $state(untrack(() => commodity));
    const current = $derived(methodOf(chosen));
    let method = $state(untrack(() => methodOf(commodity) ?? "FIFO"));
    // A different symbol starts on its own method.
    let seededFor = untrack(() => commodity);
    $effect(() => {
        if (chosen === seededFor) return;
        seededFor = chosen;
        method = methodOf(chosen) ?? "FIFO";
    });

    const DESCRIPTIONS: Record<string, string> = {
        FIFO: "first in, first out",
        LIFO: "last in, first out",
        HIFO: "highest cost first",
        AVERAGE: "average cost, per account",
        SPECID: "each sale names its lot",
        FIFOALL: "FIFO across all accounts",
        LIFOALL: "LIFO across all accounts",
        HIFOALL: "HIFO across all accounts",
        AVERAGEALL: "average cost across all accounts",
    };

    function submit(event: SubmitEvent): void {
        event.preventDefault();
        if (saving || chosen.trim() === "") return;
        onSave(chosen.trim(), method);
    }

    registerKeys({
        id: "track-lots-dialog",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [{keys: "Escape", label: "Cancel", group: "Holdings", run: () => !saving && onCancel()}],
    });
</script>

<div
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Track lots"
    data-testid="track-lots-dialog"
    use:dismissible={{trap: true, onDismiss: () => !saving && onCancel()}}
>
    <div class="modal-box max-w-md">
        <h3 class="mb-1 text-base font-semibold">Track lots</h3>
        <p class="mb-3 text-sm text-muted">
            hledger 2 keeps each purchase of a tracked commodity as its own lot, picks the lots a sale takes by the method below, and works out the realised
            gain. Ledgeline writes a <code class="font-mono">lots:</code> tag on the commodity's declaration; nothing else changes.
        </p>
        <form onsubmit={submit} class="flex flex-col gap-3">
            <label class="flex flex-col gap-1 text-xs">
                <span class="text-muted">Commodity</span>
                <select class="select w-full select-sm" bind:value={chosen} disabled={saving} data-testid="track-lots-commodity">
                    {#each commodities as symbol (symbol)}
                        <option value={symbol}>{symbol}{methodOf(symbol) === null ? "" : ` · ${methodOf(symbol)}`}</option>
                    {/each}
                </select>
            </label>
            <label class="flex flex-col gap-1 text-xs">
                <span class="text-muted">Method</span>
                <select class="select w-full select-sm" bind:value={method} disabled={saving} data-testid="track-lots-method">
                    {#each methods as name (name)}
                        <option value={name}>{name} — {DESCRIPTIONS[name] ?? name}</option>
                    {/each}
                </select>
            </label>
            {#if current !== null}
                <p class="text-xs text-muted" data-testid="track-lots-current">{chosen} is tracked by {current} now.</p>
            {/if}
            {#if error !== null}
                <div class="alert items-start rounded-box px-3 py-2 text-sm alert-error" role="alert" data-testid="track-lots-error">{error}</div>
            {/if}
            <div class="modal-action mt-1 flex-wrap">
                {#if current !== null}
                    <button
                        type="button"
                        class="btn mr-auto btn-ghost btn-sm"
                        onclick={() => onSave(chosen, null)}
                        disabled={saving}
                        data-testid="track-lots-stop"
                        title="Remove the lots: tag: hledger stops tracking this commodity's lots"
                    >
                        Stop tracking
                    </button>
                {/if}
                <button type="button" class="btn btn-ghost btn-sm" onclick={onCancel} disabled={saving}>Cancel</button>
                <button
                    type="submit"
                    class="btn btn-primary btn-sm"
                    disabled={saving || chosen.trim() === "" || method === current}
                    data-testid="track-lots-save"
                >
                    {#if saving}<span class="loading loading-xs loading-spinner"></span>{/if}
                    {current === null ? "Track lots" : "Change method"}
                </button>
            </div>
        </form>
    </div>
    <button type="button" class="modal-backdrop" onclick={onCancel} aria-label="Close" disabled={saving}></button>
</div>
