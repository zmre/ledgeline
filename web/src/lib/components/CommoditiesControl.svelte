<!-- The Commodities control: how a report shows its commodities. One button
     whose label is the choice ("As recorded", "In ₹ · at cost · 1 hidden")
     opens a panel with three parts:

      - Show in: As recorded, or one of the commodities the journal's prices
        can convert everything to (the report's `showIn`).
      - At cost: value amounts at their cost first. Offered only when the
        report has costs to use (`hasCosts`), or the choice already asks.
      - Include: a box per commodity the report holds (`present`), with
        "only" on each row to keep that one alone. The last box ticked
        can't be unticked: a report of nothing is no report.

     Shown only when the report holds two commodities or more, unless the
     parent passes its own rule as `offered`. A choice that is not As
     recorded keeps it shown, so a narrowed report can always be widened
     again.

     When the engine refuses the choice (a Show in nothing on the view
     converts into), the parent passes its sentence as `refusal`, with the
     last good offer or an empty one (`choiceOffer`): the button is marked,
     the panel says why, and As recorded or another choice is one pick away.

     Until the user has chosen (`choice` null), the control shows what the
     engine chose, the books' main money (`mainMoney`), and any change starts
     from that.

     The parent holds the choice, as with HoldingsSelect: `onChoose` gets
     the next one. Keyboard-first: `openKey` opens it with the selected
     Show in focused; ↓/↑ walk every radio and box (never changing the
     choice on their own); Space picks; on an Include row, → reaches its
     "only" and `o` applies it; Escape closes, and `dismissible` hands focus
     back to whatever opened it. -->
<script lang="ts">
    import {flushSync, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import type {LedgelineKeyGroup} from "#lib/keys/groups.js";
    import {commodityName} from "#lib/format/amounts.js";
    import type {ReportCommodities} from "#lib/reports/types.js";
    import {
        canUntick,
        AS_RECORDED_LABEL,
        choiceLabel,
        hiddenCount,
        includeAll,
        includedOf,
        isOnly,
        onlyThis,
        showsChoice,
        shownChoice,
        toggleIncluded,
        withAtCost,
        withShowIn,
        type CommodityChoice,
    } from "./commodityChoice";

    let {
        offer,
        choice: chosen,
        mainMoney = null,
        onChoose,
        openKey = null,
        keyGroup = "Reports",
        onReveal,
        testid = "commodities",
        unconverted = AS_RECORDED_LABEL,
        offered,
        refusal = null,
        compact = false,
    }: {
        /** The report's `commodities` block; null while there is none (loading, or a report without one). */
        offer: ReportCommodities | null;
        /** The user's choice; null while they have made none, in a view that then shows the books' main money. */
        choice: CommodityChoice | null;
        /** What the engine showed the report in while nothing was chosen; null for as recorded. */
        mainMoney?: string | null;
        onChoose: (next: CommodityChoice) => void;
        /** Key that opens the panel, or null for none. Static configuration. */
        openKey?: string | null;
        /** The `?` sheet section the key is listed under. Static configuration. */
        keyGroup?: LedgelineKeyGroup;
        /** Called before the panel opens from the key, so a folded bar can unfold first. */
        onReveal?: () => void;
        testid?: string;
        /** The first Show in choice (`showIn: null`): "As recorded", or "Market value" in Net worth. */
        unconverted?: string;
        /** Whether the control is worth offering for `offer`, when the view's rule is not "two commodities or more" (`offersChoice`). */
        offered?: boolean;
        /** Why the engine refused the choice, while it does (`choiceOffer`); null otherwise. */
        refusal?: string | null;
        /** The small button, to sit in a line of other small controls. */
        compact?: boolean;
    } = $props();

    const radioName = $props.id();
    let open = $state(false);
    let panel = $state<HTMLDivElement | null>(null);

    const choice = $derived(shownChoice(chosen, mainMoney));
    const shown = $derived(showsChoice(offer, chosen, offered));
    // A choice naming a commodity this report lacks keeps it listed, so it
    // can be seen and undone (a remembered or linked choice, an older range).
    const present = $derived.by(() => {
        const named = isOnly(choice) ? choice.only : choice.except;
        const listed = offer?.present ?? [];
        return [...listed, ...named.filter((name) => !listed.includes(name))];
    });
    const targets = $derived.by(() => {
        const listed = offer?.showIn ?? [];
        return choice.showIn === null || listed.includes(choice.showIn) ? listed : [...listed, choice.showIn];
    });
    // What the report itself holds: the stale rows above never count as the last one kept.
    const held = $derived(offer?.present ?? []);
    const included = $derived(new Set(includedOf(choice, present)));
    const label = $derived(choiceLabel(choice, present, unconverted));

    // Read once: `registerKeys` takes a plain object (see HoldingsSelect).
    const key = untrack(() => openKey);
    const group = untrack(() => keyGroup);
    if (key !== null) {
        registerKeys({
            id: `commodities-control-${radioName}`,
            priority: PRIORITY.widget,
            // Listed and live only while the control shows.
            bindings: [{keys: key, label: "Choose commodities…", group, run: openAndFocus, enabled: () => shown}],
        });
    }

    function openAndFocus(): void {
        onReveal?.();
        // Open, and let the DOM catch up: `.focus()` on content a closed
        // <details> (or a folded bar) hides is a silent no-op.
        open = true;
        flushSync();
        const picked = panel?.querySelector<HTMLInputElement>("input[type=radio]:checked");
        (picked ?? inputs()[0])?.focus();
    }

    const inputs = (): HTMLInputElement[] => [...(panel?.querySelectorAll<HTMLInputElement>("input:not([disabled])") ?? [])];

    /** ↓/↑ move focus through every radio and box; ←/→ are held back from the radios, which would pick as they move. */
    function onInputKey(event: KeyboardEvent): void {
        if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
            if ((event.target as HTMLInputElement).type === "radio") event.preventDefault();
            return;
        }
        if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
        const all = inputs();
        const at = all.indexOf(event.target as HTMLInputElement);
        if (at < 0) return;
        event.preventDefault();
        const next = Math.min(Math.max(at + (event.key === "ArrowDown" ? 1 : -1), 0), all.length - 1);
        all[next]?.focus();
    }

    /** On an Include row: `o` keeps it alone, → reaches its "only". */
    function onRowKey(event: KeyboardEvent, commodity: string): void {
        if (event.key === "o") {
            event.preventDefault();
            onChoose(onlyThis(choice, commodity));
        } else if (event.key === "ArrowRight") {
            event.preventDefault();
            (event.currentTarget as HTMLElement).closest("li")?.querySelector<HTMLButtonElement>("button")?.focus();
        } else {
            onInputKey(event);
        }
    }

    /** On an "only": ← back to its box, ↓/↑ as from the box. */
    function onOnlyKey(event: KeyboardEvent): void {
        if (event.key !== "ArrowLeft" && event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
        const box = (event.currentTarget as HTMLElement).closest("li")?.querySelector<HTMLInputElement>("input");
        if (box === null || box === undefined) return;
        event.preventDefault();
        if (event.key === "ArrowLeft" || box.disabled) {
            box.focus();
            return;
        }
        const all = inputs();
        const next = all.indexOf(box) + (event.key === "ArrowDown" ? 1 : -1);
        all[Math.min(Math.max(next, 0), all.length - 1)]?.focus();
    }
</script>

{#if shown && offer !== null}
    <details
        class="ll-hang-from-row dropdown dropdown-start"
        bind:open
        use:dismissible={{active: open, onDismiss: () => (open = false), outside: true}}
        data-testid={testid}
    >
        <summary
            class={["btn max-w-64", compact ? "btn-xs" : "btn-sm", refusal !== null && "btn-warning"]}
            title={refusal ?? "Which commodities the report shows, and what it shows them in"}
            aria-describedby={refusal !== null ? `${radioName}-refused` : undefined}
        >
            <span class="sr-only">Commodities:</span>
            <span class="min-w-0 truncate" data-testid="{testid}-label">{label}</span>
            <svg
                class="h-3 w-3 shrink-0 opacity-60"
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                aria-hidden="true"
            >
                <path d="m6 9 6 6 6-6" stroke-linecap="round" stroke-linejoin="round" />
            </svg>
        </summary>
        <div bind:this={panel} class="dropdown-content z-20 mt-1 w-72 max-w-[calc(100vw-2rem)] rounded-box bg-base-200 p-2 text-sm shadow-lg">
            {#if refusal !== null}
                <div id="{radioName}-refused" class="mb-1 rounded bg-warning/15 px-2 py-1 text-xs" data-testid="{testid}-refused">
                    <p class="first-letter:uppercase">{refusal}</p>
                    <p class="mt-0.5 text-muted">Pick another below, or {unconverted}.</p>
                </div>
            {/if}
            <fieldset>
                <legend class="px-2 pb-1 text-xs text-muted">Show in</legend>
                <label class="flex cursor-pointer items-center gap-2 rounded px-2 py-1 hover:bg-base-300">
                    <input
                        type="radio"
                        class="radio radio-xs"
                        name={radioName}
                        checked={choice.showIn === null}
                        onchange={() => onChoose(withShowIn(choice, null))}
                        onkeydown={onInputKey}
                        data-testid="{testid}-show-in-recorded"
                    />
                    {unconverted}
                </label>
                {#each targets as target (target)}
                    <label class="flex cursor-pointer items-center gap-2 rounded px-2 py-1 hover:bg-base-300">
                        <input
                            type="radio"
                            class="radio radio-xs"
                            name={radioName}
                            checked={choice.showIn === target}
                            onchange={() => onChoose(withShowIn(choice, target))}
                            onkeydown={onInputKey}
                            data-testid="{testid}-show-in-{target}"
                        />
                        <span class="min-w-0 truncate">In {commodityName(target)}</span>
                    </label>
                {/each}
            </fieldset>
            {#if offer.hasCosts || choice.atCost}
                <label
                    class="mt-1 flex cursor-pointer items-center gap-2 rounded border-t border-base-300 px-2 py-1 pt-2 hover:bg-base-300"
                    title="Value each amount at what was paid for it, before showing it in another commodity"
                >
                    <input
                        type="checkbox"
                        class="checkbox checkbox-xs"
                        checked={choice.atCost}
                        onchange={(event) => onChoose(withAtCost(choice, event.currentTarget.checked))}
                        onkeydown={onInputKey}
                        data-testid="{testid}-at-cost"
                    />
                    At cost
                </label>
            {/if}
            {#if present.length > 0}
                <fieldset class="mt-1 border-t border-base-300 pt-1">
                    <legend class="sr-only">Include</legend>
                    <div class="flex items-center justify-between px-2 py-1 text-xs text-muted" aria-hidden="true">
                        Include
                        {#if hiddenCount(choice, present) > 0}
                            <button type="button" class="btn btn-ghost btn-xs" onclick={() => onChoose(includeAll(choice))} data-testid="{testid}-all">
                                All
                            </button>
                        {/if}
                    </div>
                    <ul class="max-h-64 overflow-y-auto" aria-label="Commodities to include">
                        {#each present as commodity (commodity)}
                            {@const name = commodityName(commodity)}
                            <li class="flex items-center gap-1 rounded hover:bg-base-300">
                                <label class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 px-2 py-1">
                                    <input
                                        type="checkbox"
                                        class="checkbox checkbox-xs"
                                        checked={included.has(commodity)}
                                        disabled={included.has(commodity) && !canUntick(choice, commodity, held)}
                                        onchange={() => onChoose(toggleIncluded(choice, commodity, held))}
                                        onkeydown={(event) => onRowKey(event, commodity)}
                                        title={included.has(commodity) && !canUntick(choice, commodity, held)
                                            ? "At least one commodity stays included"
                                            : undefined}
                                        data-testid="{testid}-include-{commodity}"
                                    />
                                    <span class="min-w-0 truncate">{name}</span>
                                </label>
                                <button
                                    type="button"
                                    class="btn shrink-0 btn-ghost btn-xs"
                                    title="Show {name} alone (o)"
                                    aria-label="Only {name}"
                                    onclick={() => onChoose(onlyThis(choice, commodity))}
                                    onkeydown={onOnlyKey}
                                    data-testid="{testid}-only-{commodity}"
                                >
                                    only
                                </button>
                            </li>
                        {/each}
                    </ul>
                </fieldset>
            {/if}
        </div>
    </details>
{/if}
