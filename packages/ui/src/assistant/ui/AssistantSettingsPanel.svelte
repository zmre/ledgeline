<!-- Settings › Assistant (plan 49). The one place that mentions the assistant
     when it is off (A1): says so and how to turn it on (add a profile), or
     that this build doesn't include it.

     Profiles live in the global ui-prefs.toml (A2) and keys in the keychain.
     A ledger's own `[ai]` choice is hand-edited in its ledgeline.toml, so it is
     shown here, not changed. Every change re-reads the assistant's status,
     which is what shows or hides it everywhere else. -->
<script lang="ts">
    import {onMount} from "svelte";
    import {NativeApiUnavailableError} from "#ui/api/client.js";
    import {formatKeys} from "#ui/keys/chord.js";
    import type {AssistantApi} from "../api";
    import {KIND_LABELS, profileInput, TIER_HELP, TIER_LABELS, type ProfileDraft} from "../profiles";
    import type {AssistantStatus} from "../statusStore.svelte";
    import {sentence} from "../transcript";
    import type {DiscoverInput, WireAiConfig, WireDiscovery, WireProfile} from "../types";
    import ProfileEditor from "./ProfileEditor.svelte";

    /** The app's status store (Ledgeline's `assistantStatus`): its client, and the status every change re-reads. */
    let {status}: {status: AssistantStatus} = $props();

    let config = $state.raw<WireAiConfig | null>(null);
    let unsupported = $state(false);
    let loadError = $state<string | null>(null);
    /** The profile being edited: an id, "new", or null. */
    let editing = $state<string | null>(null);
    let confirmDelete = $state<string | null>(null);
    let rowError = $state<{id: string; message: string} | null>(null);
    let checks = $state<Record<string, {busy: boolean; result: WireDiscovery | null; error: string | null}>>({});

    const built = $derived(!unsupported && status.built);
    const profiles = $derived(config?.profiles ?? []);
    const editingProfile = $derived(editing === null || editing === "new" ? null : (profiles.find((p) => p.id === editing) ?? null));
    const shortcut = formatKeys("mod+j")
        .map((t) => t.text)
        .join(" ");

    const messageOf = (error: unknown): string => sentence(error instanceof Error ? error.message : String(error));

    function api(): AssistantApi | null {
        return status.api;
    }

    async function load(): Promise<void> {
        const a = api();
        if (a === null) return;
        try {
            config = await a.config();
            loadError = null;
        } catch (error) {
            if (error instanceof NativeApiUnavailableError) unsupported = true;
            else loadError = messageOf(error);
        }
    }

    /** Take a write's answer and re-read the status that gates the assistant everywhere else. */
    async function adopt(next: WireAiConfig): Promise<void> {
        config = next;
        await status.refresh();
    }

    async function save(draft: ProfileDraft, acknowledge: "read" | "propose" | undefined, key: string): Promise<string | null> {
        const a = api();
        if (a === null) return "Ledgeline isn't connected to its engine.";
        try {
            await adopt(await a.putProfile(draft.id, profileInput(draft), acknowledge));
        } catch (error) {
            return messageOf(error);
        }
        if (key !== "") {
            try {
                await adopt(await a.putKey(draft.id, key));
            } catch (error) {
                editing = draft.id;
                return `The profile was saved, but not its key: ${messageOf(error)}`;
            }
        }
        editing = null;
        return null;
    }

    async function run(id: string, action: (a: AssistantApi) => Promise<WireAiConfig>): Promise<string | null> {
        const a = api();
        if (a === null) return "Ledgeline isn't connected to its engine.";
        rowError = null;
        try {
            await adopt(await action(a));
            return null;
        } catch (error) {
            const message = messageOf(error);
            rowError = {id, message};
            return message;
        }
    }

    async function remove(profile: WireProfile): Promise<void> {
        confirmDelete = null;
        if (editing === profile.id) editing = null;
        await run(profile.id, (a) => a.deleteProfile(profile.id));
    }

    async function check(profile: WireProfile): Promise<void> {
        const a = api();
        if (a === null) return;
        checks[profile.id] = {busy: true, result: checks[profile.id]?.result ?? null, error: null};
        try {
            const result = await a.check(profile.id);
            checks[profile.id] = {busy: false, result, error: null};
            // The profile's capabilities come from the check.
            await load();
        } catch (error) {
            checks[profile.id] = {busy: false, result: null, error: messageOf(error)};
        }
    }

    /** The editor's quiet lookup of a server's models; a failure is the editor's to ignore. */
    function discover(input: DiscoverInput): Promise<WireDiscovery> {
        const a = api();
        return a === null ? Promise.reject(new Error("not connected")) : a.discover(input);
    }

    function capabilityText(found: WireDiscovery): string {
        const parts = [found.capabilities.tools ? "can use tools" : "can't use tools", found.capabilities.vision ? "reads images" : "doesn't read images"];
        if (found.capabilities.contextWindow !== null) parts.push(`${found.capabilities.contextWindow.toLocaleString()}-token context`);
        return parts.join(", ");
    }

    onMount(() => {
        void status.refresh();
        void load();
    });
</script>

<section class="flex max-w-3xl flex-col gap-4" data-testid="settings-assistant">
    <h2 class="text-base font-semibold">Assistant</h2>

    {#if !built}
        <p data-testid="ai-not-built">This build of Ledgeline doesn't include the assistant.</p>
    {:else}
        <div class="flex flex-col gap-2 text-sm" data-testid="ai-state">
            {#if status.enabled && status.profile !== null}
                <p>
                    The assistant is on, using <span class="font-medium">{status.profile.name}</span>. Press <kbd class="kbd kbd-sm">{shortcut}</kbd> to open it.
                </p>
            {:else if config?.disabledForLedger === true || status.status?.disabledForLedger === true}
                <p>The assistant is off for these books.</p>
            {:else if profiles.length > 0}
                <p>The assistant is off: none of the profiles is the default. Make one the default to turn it on.</p>
            {:else}
                <p>The assistant is off.</p>
                <p class="text-muted">
                    To turn it on, add a profile: a model server it can talk to. A model on this computer or your network (llama.cpp's llama-server, Ollama, LM
                    Studio) keeps your books on your machine. Hosted services work too. They start with Help access only: a third-party service can answer
                    general questions but doesn't see your financial details.
                </p>
            {/if}
        </div>

        {#if loadError !== null}
            <p class="text-sm text-error-text" role="alert">{loadError}</p>
        {/if}

        {#if config !== null}
            {#if config.issues.length > 0}
                <div class="alert alert-warning" data-testid="ai-issues">
                    <div>
                        <p>Some of the assistant's settings couldn't be used:</p>
                        <ul class="list-disc pl-5 text-sm">
                            {#each config.issues as issue (issue)}<li>{issue}</li>{/each}
                        </ul>
                    </div>
                </div>
            {/if}

            {#if config.disabledForLedger || config.ledgerProfile !== null}
                <p class="text-sm text-muted" data-testid="ai-ledger-override">
                    {#if config.disabledForLedger}
                        These books turn the assistant off: their <code>ledgeline.toml</code> has <code>enabled = false</code> under <code>[ai]</code>.
                    {:else}
                        These books use the profile <span class="font-mono">{config.ledgerProfile}</span>, set under <code>[ai]</code> in their
                        <code>ledgeline.toml</code>.
                    {/if}
                    To change this, edit that file. The Assistant page in the docs says how.
                </p>
            {/if}

            {#if !config.keychain}
                <p class="text-sm text-muted">API keys can't be stored on this computer, so services that need one won't work here.</p>
            {/if}

            <section class="flex flex-col gap-2">
                <h3 class="font-semibold">Profiles</h3>
                {#if profiles.length === 0}
                    <p class="text-sm text-muted">No profiles yet.</p>
                {:else}
                    <ul class="flex flex-col gap-2">
                        {#each profiles as profile (profile.id)}
                            {@const found = checks[profile.id]}
                            <li class="flex flex-col gap-2 rounded-box border border-base-content/10 p-3" data-testid="ai-profile">
                                <div class="flex flex-wrap items-center gap-2">
                                    <span class="font-medium">{profile.name}</span>
                                    <span class="text-xs text-muted">{KIND_LABELS[profile.kind]} · <span class="font-mono">{profile.model}</span></span>
                                    {#if profile.network === "hosted"}
                                        <span
                                            class="badge badge-outline badge-sm badge-warning"
                                            title="A third-party service: your messages leave this machine"
                                        >
                                            hosted
                                        </span>
                                    {:else}
                                        <span
                                            class="badge badge-outline badge-sm"
                                            title={profile.markedLocal ? "Marked as your own server" : "On this machine or your network"}
                                        >
                                            local
                                        </span>
                                    {/if}
                                    <span class="badge badge-ghost badge-sm" title={TIER_HELP[profile.access]}>{TIER_LABELS[profile.access]}</span>
                                    {#if profile.id === config.default}<span class="badge badge-sm badge-primary">default</span>{/if}
                                    {#if profile.id === config.active && profile.id !== config.default}<span class="badge badge-sm">
                                            used by these books
                                        </span>{/if}
                                    {#if profile.hasKey}
                                        <span class="text-xs text-muted">key saved</span>
                                    {:else if profile.needsKey}
                                        <span class="text-xs text-error-text">needs a key</span>
                                    {/if}
                                </div>
                                {#if profile.network === "local" || profile.kind === "openai-compatible" || profile.kind === "ollama"}
                                    <span class="font-mono text-xs break-all text-muted">{profile.url}</span>
                                {/if}

                                <div class="flex flex-wrap gap-1">
                                    <button type="button" class="btn btn-xs" onclick={() => (editing = profile.id)} disabled={editing === profile.id}>
                                        Edit
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-xs"
                                        onclick={() => void check(profile)}
                                        disabled={found?.busy === true}
                                        data-testid="ai-check"
                                    >
                                        {found?.busy === true ? "Checking…" : "Check"}
                                    </button>
                                    {#if profile.id !== config.default}
                                        <button
                                            type="button"
                                            class="btn btn-xs"
                                            onclick={() => void run(profile.id, (a) => a.setDefault(profile.id))}
                                            data-testid="ai-make-default"
                                        >
                                            Make default
                                        </button>
                                    {/if}
                                    {#if confirmDelete !== profile.id}
                                        <button
                                            type="button"
                                            class="btn ml-auto btn-outline btn-error btn-xs"
                                            onclick={() => (confirmDelete = profile.id)}
                                            data-testid="ai-delete"
                                        >
                                            Delete…
                                        </button>
                                    {/if}
                                </div>

                                {#if confirmDelete === profile.id}
                                    <div class="flex flex-wrap items-center gap-2 text-sm" data-testid="ai-delete-confirm">
                                        <span>Delete {profile.name}{profile.hasKey ? " and its saved key" : ""}?</span>
                                        <button type="button" class="btn btn-error btn-xs" onclick={() => void remove(profile)} data-testid="ai-delete-yes">
                                            Delete
                                        </button>
                                        <button type="button" class="btn btn-ghost btn-xs" onclick={() => (confirmDelete = null)}>Cancel</button>
                                    </div>
                                {/if}

                                {#if found !== undefined && !found.busy}
                                    <div class="text-sm" data-testid="ai-check-result">
                                        {#if found.error !== null}
                                            <p class="text-error-text">{found.error}</p>
                                        {:else if found.result !== null}
                                            {#if !found.result.checked}
                                                <p class="text-muted">A hosted service isn't checked. It's assumed to handle tools and images.</p>
                                            {:else if !found.result.reachable}
                                                <p class="text-error-text">The server didn't answer.</p>
                                            {:else}
                                                <p>
                                                    The server answered with {found.result.models.length}
                                                    {found.result.models.length === 1 ? "model" : "models"}.
                                                    {#if found.result.modelFound === false}<span class="text-error-text">
                                                            {profile.model} isn't one of them.
                                                        </span>{/if}
                                                </p>
                                                <p class="text-muted">This model {capabilityText(found.result)}.</p>
                                            {/if}
                                            {#if found.result.message !== null}<p class="text-muted">{sentence(found.result.message)}</p>{/if}
                                        {/if}
                                    </div>
                                {/if}

                                {#if rowError?.id === profile.id}
                                    <p class="text-sm text-error-text" role="alert">{rowError.message}</p>
                                {/if}

                                {#if editing === profile.id && editingProfile !== null}
                                    {#key profile.id}
                                        <ProfileEditor
                                            saved={editingProfile}
                                            taken={profiles.map((p) => p.id)}
                                            keychain={config.keychain}
                                            models={found?.result?.models ?? []}
                                            onSave={save}
                                            onCancel={() => (editing = null)}
                                            onRemoveKey={() => run(profile.id, (a) => a.deleteKey(profile.id))}
                                            onDiscover={discover}
                                        />
                                    {/key}
                                {/if}
                            </li>
                        {/each}
                    </ul>
                {/if}

                {#if editing === "new"}
                    <ProfileEditor
                        saved={null}
                        taken={profiles.map((p) => p.id)}
                        keychain={config.keychain}
                        onSave={save}
                        onCancel={() => (editing = null)}
                        onDiscover={discover}
                    />
                {:else}
                    <div>
                        <button type="button" class="btn btn-sm" onclick={() => (editing = "new")} data-testid="ai-add">Add profile</button>
                    </div>
                {/if}
                {#if rowError?.id === ""}
                    <p class="text-sm text-error-text" role="alert">{rowError.message}</p>
                {/if}
                {#if profiles.length > 1 && config.default !== null}
                    <div>
                        <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            title="With several profiles and no default, the assistant is off unless the books pick one"
                            onclick={() => void run("", (a) => a.setDefault(null))}
                        >
                            Clear the default
                        </button>
                    </div>
                {/if}
            </section>

            <p class="text-sm text-muted">Each answer shows what was sent to the model, so you can see what left this machine.</p>
        {/if}
    {/if}
</section>
