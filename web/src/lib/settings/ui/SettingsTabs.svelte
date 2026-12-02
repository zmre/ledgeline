<!-- Settings tab strip: daisyUI tabs, one per screen. Same markup, same
     $bindable contract as ImportTabs/ReportTabs, so every subnav in the app
     stays the same thing to look at and to operate. -->
<script lang="ts">
    import HScroll from "#ui/components/HScroll.svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {isNative} from "#ui/native/detect.js";
    import {updates} from "#lib/update/store.svelte.js";
    import {TAB_LABELS, TAB_ORDER, type SettingsTab} from "#lib/settings/params.js";

    let {tab = $bindable()}: {tab: SettingsTab} = $props();

    // The iOS app (plan 42) runs no background price updater or bank sync
    // (both live in the desktop server's main loop), so the tabs that only
    // configure them go.
    const hosted = isNative() ? TAB_ORDER.filter((t) => t !== "prices" && t !== "sync") : TAB_ORDER;
    // Books (plan 45) exists only with the accrual helpers on (D-gate): no tab, no number key.
    // General (plan 53) holds only the update check for now, so it goes where
    // the engine can't check (a nix install, an older engine, the iOS app).
    const tabs = $derived(hosted.filter((t) => (t !== "books" || accrual.enabled) && (t !== "general" || updates.available)));

    // Digits 1–9 number the VISIBLE tabs, in strip order, so the key you read
    // off the strip is the key you press: with Books hidden, 9 is Assistant.
    // The layer registers once (see registerKeys), so each digit is a slot
    // that reads `tabs` when pressed, and its help label reads it too.
    registerKeys({
        id: "settings-tabs",
        priority: PRIORITY.page,
        bindings: Array.from({length: 9}, (_, at) => ({
            keys: String(at + 1),
            get label() {
                const t = tabs[at];
                return t === undefined ? "" : TAB_LABELS[t];
            },
            group: "Settings" as const,
            enabled: () => tabs[at] !== undefined,
            run: () => {
                const t = tabs[at];
                if (t !== undefined) tab = t;
            },
        })),
    });
</script>

<!-- One line that scrolls sideways rather than wrapping: a wrapped strip on a
     phone is two or three rows of tabs before any content. -->
<HScroll reveal={tab}>
    <div role="tablist" class="tabs-border tabs w-max min-w-full flex-nowrap" aria-label="Settings">
        {#each tabs as t (t)}
            <button type="button" role="tab" class="tab whitespace-nowrap {t === tab ? 'tab-active' : ''}" aria-selected={t === tab} onclick={() => (tab = t)}>
                {TAB_LABELS[t]}
            </button>
        {/each}
    </div>
</HScroll>
