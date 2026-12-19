<!-- Settings (`mod+,`): a page, as Ledgeline's is, with its
     sections as tabs in the URL (`?section=`): General (theme and text size,
     "Keep dashboards updated", the external editor),
     Accounts (the accounts editor and its journal; `g a`) and Assistant. Done
     or Escape goes back to the tab you came from. -->
<script lang="ts">
    import RememberLastReport from "#lib/components/RememberLastReport.svelte";
    import KeepUpdated from "#lib/components/KeepUpdated.svelte";
    import EditorSettings from "#lib/components/EditorSettings.svelte";
    import {onMount, untrack} from "svelte";
    import {goto} from "$app/navigation";
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import AppearancePanel from "#ui/theme/AppearancePanel.svelte";
    import ErrorBoundary from "#ui/errors/ErrorBoundary.svelte";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import AssistantSettingsPanel from "#ui/assistant/ui/AssistantSettingsPanel.svelte";
    import {app} from "#lib/app.svelte.js";
    import {assistantStatus} from "#lib/assistant/app.svelte.js";
    import AccountsSettings from "#lib/components/AccountsSettings.svelte";
    import {settingsHref, type SettingsSection} from "#lib/nav.js";
    import {shell} from "#lib/shell.svelte.js";
    import {uiPrefs} from "#lib/uiPrefs.svelte.js";

    const SECTIONS: readonly {id: SettingsSection; label: string}[] = [
        {id: "general", label: "General"},
        {id: "accounts", label: "Accounts"},
        {id: "assistant", label: "Assistant"},
    ];

    const section = $derived.by((): SettingsSection => {
        const asked = page.url.searchParams.get("section");
        return SECTIONS.some((s) => s.id === asked) ? (asked as SettingsSection) : "general";
    });
    const accountsShown = $derived(section === "accounts" && app.folder?.open === true);

    function close(): void {
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
        void goto(`${resolve("/")}${shell.returnTo}`);
    }

    registerKeys({id: "settings-page", priority: PRIORITY.page, bindings: [{keys: "Escape", label: "Close settings", group: "Global", run: close}]});

    let heading = $state<HTMLElement | null>(null);
    onMount(() => {
        // A report left open would keep the report scope's keys.
        untrack(() => void app.select(null));
        heading?.focus();
    });
</script>

<svelte:head><title>Settings — Ledgeline Reporter</title></svelte:head>

<section class="flex min-h-0 flex-1 flex-col overflow-auto" aria-label="Settings" data-testid="settings">
    <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-base-300 px-3 py-1.5">
        <h2 class="mr-2 text-base font-semibold outline-none" tabindex="-1" bind:this={heading}>Settings</h2>
        <!-- eslint-disable svelte/no-navigation-without-resolve -- the shell's hrefs come from nav.ts, which resolve()s the path; only the query is added -->
        <nav class="tabs-border mr-auto tabs tabs-sm" aria-label="Settings sections">
            {#each SECTIONS as s (s.id)}
                <a
                    href={settingsHref(s.id)}
                    class="tab {section === s.id ? 'tab-active' : ''}"
                    aria-current={section === s.id ? "page" : undefined}
                    data-testid="settings-tab-{s.id}"
                >
                    {s.label}
                </a>
            {/each}
        </nav>
        <!-- eslint-enable svelte/no-navigation-without-resolve -->
        <button type="button" class="btn btn-sm" data-control onclick={close} data-testid="settings-done">Done</button>
    </div>
    <div class="flex min-h-0 flex-1 flex-col gap-4 p-4">
        <!-- A section that throws while rendering shows its message here; the tabs keep working. -->
        <ErrorBoundary label="The {SECTIONS.find((s) => s.id === section)?.label ?? 'these'} settings" testid="settings-panel-error" resetKey={section}>
            {#if section === "general"}
                <AppearancePanel
                    theme={uiPrefs.theme}
                    uiScale={uiPrefs.uiScale}
                    onTheme={(id) => (uiPrefs.theme = id)}
                    onScale={(s) => (uiPrefs.uiScale = s)}
                />
                <!-- MERGE SEAM (sync): Ledgeline's automatic sync, the one sync setting here. -->
                <KeepUpdated />
                <EditorSettings />
                {#if app.folder?.open === true}
                    <section class="mt-6 flex flex-col gap-1" aria-label="This folder">
                        <h3 class="font-semibold">This folder</h3>
                        <RememberLastReport />
                        <p class="text-xs text-base-content/60">Saved in the folder's <code>ledgeline.toml</code>.</p>
                    </section>
                {/if}
            {:else if section === "accounts"}
                {#if accountsShown}
                    <AccountsSettings />
                {:else}
                    <p class="text-base-content/70">Open a folder with your journals to edit its accounts.</p>
                {/if}
            {:else}
                <!-- MERGE SEAM (assistant): the assistant's profiles, shared with Ledgeline. -->
                <AssistantSettingsPanel status={assistantStatus} />
            {/if}
        </ErrorBoundary>
    </div>
</section>
