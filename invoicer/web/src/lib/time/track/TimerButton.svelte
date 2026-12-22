<!-- The round timer button, bottom right on every screen (as Reporter's
     round + is), the iOS app's and a narrow window's too: a stopwatch that
     opens the tracker's panel (LampPanel, the one the sidebar's lamp opens),
     above the button and anchored to it. The panel works as it does at the
     lamp: its keys while it is open, Escape, `T` or a click outside closes
     it, and focus comes back to the button. `T` itself still opens the
     lamp's, so the button's tooltip names no key. There is one panel at a
     time (`TrackerPanel`, the layout's): opening it here closes it at the
     lamp, and the other way round.

     While a timer runs the button turns the success colour and carries a
     dot, and its name says "running" with the account and its figure (as
     the lamp counts it), so colour is never the only sign.
     Before time tracking is set up its panel points to Track's setup, as
     the lamp's does. Nothing while the tracker's state is unknown. The
     layout leaves it out when Settings turns it off; printing leaves it out
     too. app.css places it (above the home indicator in the iOS app) and
     gives <main> and the toasts room for it (`ll-timer-button`). -->
<script lang="ts">
    import {tick, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import Icon from "#lib/components/Icon.svelte";
    import LampPanel from "./LampPanel.svelte";
    import type {MenuBarTimer} from "./menuBar.svelte.js";
    import {TrackerPanel} from "./panel.svelte.js";
    import type {Tracker} from "./tracker.svelte.js";

    let {
        tracker,
        trackHref,
        onPick = () => {},
        panel = new TrackerPanel(),
        menuBar = null,
    }: {
        tracker: Tracker;
        trackHref: string;
        /** An empty slot 1–9 pressed in the panel: Track, its picker open for that slot. */
        onPick?: (key: number) => void;
        /** Where the panel is open, shared with the lamp (the layout's); a button of its own otherwise. */
        panel?: TrackerPanel;
        /** The menu bar timer's first-use card, for the panel (the layout's). */
        menuBar?: MenuBarTimer | null;
    } = $props();

    const uid = $props.id();
    const shown = $derived(tracker.state);
    const running = $derived(shown?.running ?? null);
    const open = $derived(panel.at === "button");
    const name = $derived(running !== null ? `Time tracker, running: ${running.label}, ${tracker.runningText}` : "Time tracker");

    let button = $state<HTMLButtonElement | null>(null);

    function show(): void {
        // The opener dismissible restores to (Safari doesn't focus a clicked button).
        button?.focus();
        panel.open("button");
    }

    /** Close, focus back on the button. */
    function close(): void {
        if (!open) return;
        panel.close("button");
        void tick().then(() => button?.focus());
    }

    function toggle(): void {
        if (open) close();
        else show();
    }

    // The panel is gone with the state (the books closed), or with the button.
    $effect(() => {
        if (shown === null) untrack(() => panel.close("button"));
    });
    $effect(() => () => untrack(() => panel.close("button")));

    // `T` closes this panel as it closes the lamp's (the panel's footer says
    // so); it opens only the lamp's. Off the `?` sheet: the lamp's `T` is there.
    registerKeys({
        id: "invoicer-timer-button",
        priority: PRIORITY.transient,
        bindings: [{keys: "T", label: "Close the time tracker", group: "Time", help: false, enabled: () => open, run: close}],
    });
</script>

{#if shown !== null}
    <div class="print:hidden" data-testid="timer-button-host" use:dismissible={{onDismiss: () => close(), active: open, outside: true}}>
        <button
            bind:this={button}
            type="button"
            class="ll-timer-button btn fixed right-6 z-20 btn-circle shadow-lg btn-lg {running !== null ? 'btn-success' : 'btn-primary'}"
            aria-label={name}
            aria-haspopup="dialog"
            aria-expanded={open}
            aria-controls={open ? `${uid}-panel` : undefined}
            title={name}
            onclick={toggle}
            data-testid="timer-button"
            data-running={running !== null}
        >
            <Icon name="stopwatch" class="size-6" />
            {#if running !== null}
                <span class="absolute top-1.5 right-1.5 size-2.5 rounded-full bg-success-content" aria-hidden="true" data-testid="timer-button-dot"></span>
            {/if}
        </button>
        {#if open}
            <LampPanel
                {tracker}
                {trackHref}
                id="{uid}-panel"
                placement="button"
                search={panel.search}
                onSearched={() => (panel.search = false)}
                {onPick}
                onClose={() => close()}
                {menuBar}
            />
        {/if}
    </div>
{/if}
