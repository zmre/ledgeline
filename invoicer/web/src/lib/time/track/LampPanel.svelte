<!-- The lamp's tracker: a compact panel the lamp opens
     (click, or `T` from any screen), so a slot can be started, switched,
     moved or noted without leaving the page. TimeLamp owns it: anchored to
     the lamp, Escape or a click outside closes it, and focus goes back to
     the lamp. The round timer button (TimerButton) opens the same panel,
     above itself (`placement`), and owns it the same way.

     At the top, the running line: its account, since when, its live figure
     (what Settings has it count: the account's time today, all of today's,
     or this stretch), −step / +step (its start, as Track's `+`/`-` on the
     running slot), Note and Stop. Above it, on the macOS desktop app's first
     use of the tracker, a card offers the menu bar timer (`menuBar`: Open
     menu bar timer, Not now, No thanks). It doesn't take the focus, so the
     digits work as ever; Not now and No thanks have keys of their own while
     it shows (`l`, `x`), Shift+Tab from the slots reaches its buttons, and
     the dialog's description is the card's question, so a screen reader
     reads it on the way in. Below, the ten slots as Track has them, each with its digit,
     name and today's total; a press does what it does on Track (stop the
     running one, switch to another), and j/k (or ↓/↑) move the focus
     between them. Slot 0 is Other… here: its key and a click open the
     account search, the account it remembers shown beside it and first in
     the search; an empty slot 1–9 opens Track with its picker (`onPick`), as
     the app-wide keys do. `search` (New → Start timer…) opens that account
     search at once, from slot 0, so Escape there leaves the panel open on
     it. Before time tracking is set up, it points to Track's setup instead.
     At the foot, Open Track, and Menu bar timer wherever the Timer can open.

     `m`, the card's Open and the foot's Menu bar timer open the Timer, whose
     own panel then takes over: this one closes. A failure says why where
     it was asked for, in the card while it shows (`card`), else above the
     foot (`panel`).

     Its keys, while it is open and over any page's: the digits, j/k and
     ↓/↑, `+`/`-`, `n`, `.` and `m` (and the card's `l` and `x`); they are a
     transient layer, so they beat Track's own and a list's j/k. The state
     and every write are the shared tracker's. -->
<script lang="ts">
    import {onMount, untrack} from "svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY, type Binding} from "#ui/keys/types.js";
    import {upDownBindings} from "#lib/keys/upDown.js";
    import {SLOT_KEYS} from "#lib/time/keys.js";
    import AccountPicker from "./AccountPicker.svelte";
    import NoteField from "./NoteField.svelte";
    import {durationText} from "../duration.js";
    import {clockOf, elapsedText, rememberedOf, slotAria, slotSeconds, slotTitle} from "./format.js";
    import type {MenuBarTimer} from "./menuBar.svelte.js";
    import {failureText, type Tracker} from "./tracker.svelte.js";

    let {
        tracker,
        trackHref,
        id,
        placement = "lamp",
        search = false,
        onSearched = () => {},
        onPick,
        onClose,
        menuBar = null,
    }: {
        tracker: Tracker;
        trackHref: string;
        /** The panel's id, for the opener's `aria-controls`. */
        id: string;
        /** Beside the sidebar's lamp (under the bar in a narrow window), or above the timer button. */
        placement?: "lamp" | "button";
        /** Open the account search now (New → Start timer…). */
        search?: boolean;
        /** The search asked for is up (or can't be, before setup): the opener stops asking. */
        onSearched?: () => void;
        /** An empty slot 1–9: Track, its picker open for that slot. */
        onPick: (key: number) => void;
        /** Close the panel (focus goes back to the lamp). */
        onClose: () => void;
        /** The menu bar timer (the layout's): its first-use card and the foot's opener; neither without it. */
        menuBar?: MenuBarTimer | null;
    } = $props();

    // The lamp's panel hangs from the lamp's wrapper. The button's is fixed
    // above the button, which app.css places (`ll-timer-panel`, above the
    // home indicator in the iOS app) and narrows to fit a phone.
    const PLACEMENT = {
        lamp: "absolute top-full right-2 left-2 mt-1 max-h-[calc(100vh-6rem)] md:top-0 md:right-auto md:left-full md:mt-0 md:ml-1 md:w-80",
        button: "ll-timer-panel fixed right-6 w-80 max-w-[calc(100vw-3rem)]",
    } as const;

    const uid = $props.id();
    const shown = $derived(tracker.state);
    const configured = $derived(shown?.configured === true);
    const slots = $derived(shown?.slots ?? []);
    const running = $derived(shown?.running ?? null);
    const step = $derived(shown?.step ?? 5);
    const recents = $derived(slots.filter((s) => s.kind === "recent" && s.account !== null).map((s) => s.account as string));

    let noting = $state(false);
    let picking = $state(false);
    let names = $state<string[] | null>(null);
    let pickError = $state<string | null>(null);
    let pickBusy = $state(false);
    let noteButton = $state<HTMLButtonElement | null>(null);
    let setupLink = $state<HTMLAnchorElement | null>(null);
    const buttons: Record<number, HTMLButtonElement | undefined> = {};

    /** The running slot, else slot 1. */
    function focusSlots(): void {
        (buttons[running?.slot ?? 1] ?? buttons[1])?.focus();
    }

    // Into the panel on open: the running slot, else slot 1 (setup's link
    // before setup). The menu bar timer's card, if this is its first use,
    // shows above without taking the focus, and goes when the panel closes.
    onMount(() => {
        if (!configured) setupLink?.focus();
        else focusSlots();
        untrack(() => menuBar?.panelOpened(configured));
        return () => menuBar?.panelClosed();
    });

    const offerMenuBar = $derived(menuBar?.offered(configured) ?? false);
    const cardError = $derived(menuBar?.errorAt("card") ?? null);
    const panelError = $derived(menuBar?.errorAt("panel") ?? null);
    /** Whether the Timer can open from here now: set up, available, and no open under way. */
    const canOpenMenuBar = (): boolean => configured && menuBar !== null && menuBar.available && !menuBar.busy;

    /** A card's answer: it goes, and the focus goes back to the slots rather than the page. */
    function answered(answer: () => void): void {
        answer();
        queueMicrotask(focusSlots);
    }

    /** Open the menu bar timer, for the card while it shows, else for the panel: opened, its panel takes over from this one. */
    async function openMenuBar(): Promise<void> {
        if (menuBar !== null && (await menuBar.open(offerMenuBar ? "card" : "panel"))) onClose();
    }

    /** Whether the card's keys act now: it shows and no open is under way. */
    const cardKeys = (): boolean => offerMenuBar && menuBar !== null && !menuBar.busy;

    // New → Start timer…: the account search, as `0` opens it, from slot 0
    // (where its Escape puts focus back). Asked for again while open, again.
    $effect(() => {
        if (!search) return;
        untrack(() => {
            if (configured) {
                buttons[0]?.focus();
                openPicker();
            }
            onSearched();
        });
    });

    // The running line's note closes with the line it was for.
    $effect(() => {
        if (running === null) noting = false;
    });

    function openPicker(): void {
        picking = true;
        pickError = null;
        if (names !== null) return;
        tracker.api.accountNames().then(
            (list) => (names = list),
            (error: unknown) => {
                names = [];
                pickError = `The accounts couldn't be read. ${failureText(error)}`;
            }
        );
    }

    /** A digit: what it does on Track (0 always picks; an empty slot opens Track's picker). */
    function press(key: number): void {
        if (!configured) return;
        if (key === 0) openPicker();
        else if (tracker.slot(key)?.account == null) {
            onPick(key);
            onClose();
        } else void tracker.toggle(key);
    }

    /** j/k (↓/↑): the focus to the slot below or above; from outside the slots, to the running one (else 1). */
    function moveFocus(by: 1 | -1): void {
        const keys = slots.map((s) => s.key);
        const at = keys.findIndex((key) => buttons[key] !== undefined && buttons[key] === document.activeElement);
        if (at === -1) return focusSlots();
        const next = keys[Math.min(keys.length - 1, Math.max(0, at + by))];
        if (next !== undefined) buttons[next]?.focus();
    }

    async function chosen(account: string, created: boolean): Promise<void> {
        pickBusy = true;
        pickError = null;
        try {
            if (created) {
                await tracker.api.declare(account);
                names = null;
            }
            void tracker.toggleAccount(account);
            picking = false;
        } catch (error) {
            pickError = failureText(error);
        } finally {
            pickBusy = false;
        }
    }

    function adjust(sign: 1 | -1): void {
        if (running === null) return;
        void tracker.adjust({account: running.account}, sign * step);
    }

    function note(): void {
        if (running !== null) noting = true;
    }

    function closeNote(): void {
        noting = false;
        queueMicrotask(() => noteButton?.focus());
    }

    async function saveNote(text: string): Promise<void> {
        if (running === null) return;
        await tracker.saveNote({account: running.account}, text);
        closeNote();
    }

    const isRunning = (): boolean => configured && running !== null;
    const digits: Binding[] = SLOT_KEYS.map((key) => ({
        keys: String(key),
        label: key === 1 ? "Start or stop slot 1 in the tracker (2–9 likewise; 0 picks another account)" : `Start or stop slot ${key} in the tracker`,
        group: "Time",
        help: key === 1,
        enabled: () => configured,
        run: () => press(key),
    }));
    registerKeys({
        id: "invoicer-time-lamp-panel",
        priority: PRIORITY.transient,
        bindings: [
            ...digits,
            ...upDownBindings({
                group: "Time",
                next: "Next slot in the tracker",
                previous: "Previous slot in the tracker",
                enabled: () => configured,
                move: moveFocus,
            }),
            {keys: "+", label: "Start the running timer a step earlier", group: "Time", enabled: isRunning, run: () => adjust(1)},
            {keys: "=", label: "Start the running timer a step earlier", group: "Time", help: false, enabled: isRunning, run: () => adjust(1)},
            {keys: "-", label: "Start the running timer a step later", group: "Time", enabled: isRunning, run: () => adjust(-1)},
            {keys: "n", label: "Write a note on the running timer", group: "Time", enabled: isRunning, run: note},
            {keys: ".", label: "Stop the timer", group: "Time", enabled: isRunning, run: () => void tracker.stop()},
            {keys: "m", label: "Open the menu bar timer", group: "Time", enabled: canOpenMenuBar, run: () => void openMenuBar()},
            // The menu bar timer's card, while it shows.
            {keys: "l", label: "Menu bar timer: not now", group: "Time", enabled: cardKeys, run: () => answered(() => menuBar?.later())},
            {keys: "x", label: "Menu bar timer: no thanks", group: "Time", enabled: cardKeys, run: () => answered(() => menuBar?.decline())},
        ],
    });
</script>

<div
    {id}
    class="{PLACEMENT[placement]} z-40 flex flex-col gap-3 overflow-y-auto rounded-box border border-base-300 bg-base-100 p-3 text-base-content shadow-lg"
    role="dialog"
    aria-labelledby="{uid}-title"
    aria-describedby={offerMenuBar ? `${uid}-menubar-text` : undefined}
    data-placement={placement}
    data-testid="time-lamp-panel"
>
    <header class="flex items-baseline gap-2">
        <h2 id="{uid}-title" class="text-sm font-semibold">Time tracker</h2>
        {#if configured}
            <span class="ml-auto text-xs text-base-content/70" data-testid="time-lamp-panel-today">
                <span class="font-medium text-base-content tabular-nums">{durationText(tracker.todaySeconds)}</span> today
            </span>
        {/if}
        <button
            type="button"
            class="btn btn-square btn-ghost btn-xs {configured ? '' : 'ml-auto'}"
            aria-label="Close the tracker"
            onclick={onClose}
            data-testid="time-lamp-close"
        >
            ✕
        </button>
    </header>

    {#if !configured}
        <p class="text-sm text-base-content/70">
            Time tracking isn't set up for these books yet. Track sets it up: who is tracking and where the time files go.
        </p>
        <!-- eslint-disable svelte/no-navigation-without-resolve -- the layout resolves it -->
        <a bind:this={setupLink} href={trackHref} class="btn btn-primary btn-sm" onclick={onClose} data-testid="time-lamp-panel-setup">Set up time tracking</a>
        <!-- eslint-enable svelte/no-navigation-without-resolve -->
    {:else}
        {#if offerMenuBar && menuBar !== null}
            <section
                class="flex flex-col gap-2 rounded-field border border-base-300 bg-base-200 px-2 py-2 text-sm"
                aria-labelledby="{uid}-menubar-title"
                data-testid="time-menubar-offer"
            >
                <p id="{uid}-menubar-text">
                    <strong id="{uid}-menubar-title">Keep the timer in the menu bar?</strong>
                    It keeps running when the Invoicer is closed, and {menuBar.hotkey} opens it from any app.
                    <span class="sr-only">{menuBar.available ? "Press m to open it, " : "Press "}l for not now, or x for no thanks.</span>
                </p>
                {#if cardError !== null}
                    <p class="text-xs text-base-content/70" role="alert" data-testid="time-menubar-error">{cardError}</p>
                {/if}
                <div class="flex flex-wrap gap-1">
                    {#if menuBar.available}
                        <button
                            type="button"
                            class="btn btn-primary btn-xs"
                            disabled={menuBar.busy}
                            onclick={() => void openMenuBar()}
                            data-testid="time-menubar-open"
                        >
                            Open menu bar timer <kbd class="kbd kbd-xs">m</kbd>
                        </button>
                    {/if}
                    <button
                        type="button"
                        class="btn btn-xs"
                        disabled={menuBar.busy}
                        onclick={() => answered(() => menuBar?.later())}
                        data-testid="time-menubar-later"
                    >
                        Not now <kbd class="kbd kbd-xs">l</kbd>
                    </button>
                    <button
                        type="button"
                        class="btn btn-ghost btn-xs"
                        disabled={menuBar.busy}
                        onclick={() => answered(() => menuBar?.decline())}
                        data-testid="time-menubar-decline"
                    >
                        No thanks <kbd class="kbd kbd-xs">x</kbd>
                    </button>
                </div>
            </section>
        {/if}
        {#if tracker.message !== null}
            <p class="text-xs text-base-content/70" role="status" data-testid="time-lamp-panel-message">{tracker.message}</p>
        {/if}

        <section
            class="flex flex-col gap-2 rounded-field border px-2 py-2 {running !== null ? 'border-success/40 bg-success/10' : 'border-base-300'}"
            aria-label="Running timer"
            data-testid="time-lamp-panel-running"
        >
            {#if running !== null}
                <div class="flex items-center gap-2 text-sm">
                    <span class="text-success" aria-hidden="true">▶</span>
                    <span class="min-w-0 flex-1 truncate font-medium">{running.label}</span>
                    <span class="text-xs text-base-content/60">since {clockOf(running.since)}</span>
                    <span class="font-semibold tabular-nums" data-testid="time-lamp-panel-figure">{tracker.runningText}</span>
                </div>
                <div class="flex flex-wrap gap-1">
                    <button type="button" class="btn btn-xs" aria-label="Start {step} minutes later" onclick={() => adjust(-1)} data-testid="time-lamp-minus">
                        − {step}m <kbd class="kbd kbd-xs">-</kbd>
                    </button>
                    <button type="button" class="btn btn-xs" aria-label="Start {step} minutes earlier" onclick={() => adjust(1)} data-testid="time-lamp-plus">
                        + {step}m <kbd class="kbd kbd-xs">+</kbd>
                    </button>
                    <button type="button" class="btn btn-xs" bind:this={noteButton} onclick={note} aria-pressed={noting} data-testid="time-lamp-note-open">
                        Note <kbd class="kbd kbd-xs">n</kbd>
                    </button>
                    <button type="button" class="btn ml-auto btn-xs" onclick={() => void tracker.stop()} data-testid="time-lamp-stop">
                        Stop <kbd class="kbd kbd-xs">.</kbd>
                    </button>
                </div>
                {#if noting}
                    <NoteField label={running.label} initial={running.note ?? ""} onSave={saveNote} onCancel={closeNote} />
                {/if}
            {:else}
                <p class="flex items-center gap-2 text-sm text-base-content/70">
                    <span class="text-base-content/50" aria-hidden="true">■</span> No active timer.<span class="key-hint">
                        Press a slot's digit to start it.
                    </span>
                </p>
            {/if}
        </section>

        <ol class="flex flex-col gap-0.5" aria-label="Slots" data-testid="time-lamp-slots">
            {#each slots as slot (slot.key)}
                <li>
                    <button
                        bind:this={buttons[slot.key]}
                        type="button"
                        class="flex w-full items-center gap-2 rounded-field px-2 py-1 text-left text-sm {slot.running ? 'bg-success/10' : 'hover:bg-base-200'}"
                        aria-pressed={slot.running}
                        aria-label={slotAria(slot, slotSeconds(slot, tracker.elapsed))}
                        onclick={() => press(slot.key)}
                        data-testid="time-lamp-slot-{slot.key}"
                    >
                        <kbd class="kbd kbd-xs">{slot.key}</kbd>
                        <span class={slot.running ? "text-success" : "text-base-content/40"} aria-hidden="true">
                            {slot.running ? "▶" : slot.key === 0 ? "⋯" : "○"}
                        </span>
                        <span class="min-w-0 flex-1 truncate {slot.account === null ? 'text-base-content/50' : ''}">
                            {slotTitle(slot)}
                            {#if rememberedOf(slot) !== null}
                                <span class="ml-1 text-xs text-base-content/60" data-testid="time-lamp-slot-0-remembered">{rememberedOf(slot)}</span>
                            {/if}
                        </span>
                        <span
                            class="text-xs tabular-nums {slot.running ? 'font-semibold' : 'text-base-content/70'}"
                            data-testid="time-lamp-slot-{slot.key}-today"
                        >
                            {slot.running ? elapsedText(slotSeconds(slot, tracker.elapsed)) : durationText(slotSeconds(slot, tracker.elapsed))}
                        </span>
                    </button>
                </li>
            {/each}
        </ol>

        {#if panelError !== null}
            <p class="text-xs text-error" role="alert" data-testid="time-lamp-menubar-error">{panelError}</p>
        {/if}
        <footer class="flex items-center gap-2 text-xs text-base-content/60">
            <!-- eslint-disable svelte/no-navigation-without-resolve -- the layout resolves it -->
            <a href={trackHref} class="link link-hover" onclick={onClose} data-testid="time-lamp-open-track">Open Track</a>
            <!-- eslint-enable svelte/no-navigation-without-resolve -->
            {#if menuBar?.available}
                <button type="button" class="link link-hover" disabled={menuBar.busy} onclick={() => void openMenuBar()} data-testid="time-lamp-open-menubar">
                    Menu bar timer <kbd class="kbd kbd-xs">m</kbd>
                </button>
            {/if}
            <span class="ml-auto"><kbd class="kbd kbd-xs">T</kbd> or <kbd class="kbd kbd-xs">Esc</kbd> closes</span>
        </footer>
    {/if}
</div>

{#if picking}
    <AccountPicker
        title="Track another account"
        {names}
        {recents}
        current={slots.find((s) => s.key === 0)?.account ?? null}
        error={pickError}
        busy={pickBusy}
        onChoose={(account, created) => void chosen(account, created)}
        onCancel={() => (picking = false)}
    />
{/if}
