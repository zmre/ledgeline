<script lang="ts">
    // What a name in the file is, picked from a list of plain words with a
    // sentence for each. In the page rather than over it, so the row it is
    // about stays in view.
    //
    // It has the keyboard while it is open: a digit picks, j/k or the arrows
    // move, Enter picks the marked one, Escape closes.
    import {TYPING_ATTRIBUTE} from "#ui/ui/typing.js";
    import {keyHintsShown} from "#ui/keys/hint.svelte.js";
    import {KIND_WORDS} from "../bookMapping";
    import type {SourceKind} from "../importTypes";

    let {
        kinds,
        current,
        label,
        onPick,
        onClose,
    }: {
        kinds: readonly SourceKind[];
        current: SourceKind | null;
        /** Whose kind it is. */
        label: string;
        onPick: (kind: SourceKind) => void;
        onClose: () => void;
    } = $props();

    const uid = $props.id();
    // Where the mark begins; it moves on its own from there.
    // svelte-ignore state_referenced_locally
    let at = $state(Math.max(0, current === null ? 0 : kinds.indexOf(current)));

    function takeFocus(node: HTMLElement): void {
        node.focus({preventScroll: true});
    }

    function onKeydown(event: KeyboardEvent): void {
        if (event.metaKey || event.ctrlKey || event.altKey) return;
        const digit = /^[1-9]$/.test(event.key) ? Number(event.key) - 1 : -1;
        if (digit >= 0) {
            if (digit < kinds.length) onPick(kinds[digit]);
        } else if (event.key === "ArrowDown" || event.key === "j") at = Math.min(at + 1, kinds.length - 1);
        else if (event.key === "ArrowUp" || event.key === "k") at = Math.max(at - 1, 0);
        else if (event.key === "Home") at = 0;
        else if (event.key === "End") at = kinds.length - 1;
        else if (event.key === "Enter" || event.key === " ") onPick(kinds[at]);
        else if (event.key === "Escape") onClose();
        else return;
        event.preventDefault();
    }
</script>

<div
    role="listbox"
    tabindex="0"
    aria-label={label}
    aria-activedescendant="{uid}-{at}"
    class="gap-0.5 rounded-box border border-base-content/15 bg-base-100 p-1 outline-none @2xl:columns-2"
    {...{[TYPING_ATTRIBUTE]: ""}}
    use:takeFocus
    onkeydown={onKeydown}
    data-testid="kind-picker"
>
    {#each kinds as kind, i (kind)}
        <button
            type="button"
            id="{uid}-{i}"
            role="option"
            tabindex="-1"
            aria-selected={kind === current}
            class={[
                "flex w-full break-inside-avoid items-baseline gap-2 rounded-field px-2 py-1.5 text-left",
                i === at ? "bg-primary/15" : "hover:bg-base-200",
            ]}
            onclick={() => onPick(kind)}
            onpointermove={() => (at = i)}
        >
            {#if keyHintsShown()}<kbd class={["kbd w-5 shrink-0 kbd-xs", i >= 9 && "invisible"]}>{i + 1}</kbd>{/if}
            <span class="min-w-0">
                <span class={["block text-sm", kind === current && "font-semibold"]}>{KIND_WORDS[kind].label}</span>
                <span class="block text-xs text-muted">{KIND_WORDS[kind].meaning}</span>
            </span>
        </button>
    {/each}
</div>
