<!-- Add or edit an assistant profile (plan 49 §4.1, §4.2, A7).

     Says where the server is before anything is saved ("on your network" or
     "a third-party service"), and before a third-party service is given more
     than Help access, shows what would leave the machine; for Propose, a
     second, stronger warning. The engine refuses a raised hosted tier without
     that acknowledgement, and a refusal we didn't predict (a URL the engine
     classifies differently) brings up the same warning.

     The API key is a password field, sent once and never shown again: the
     engine keeps it in the keychain and only says whether one is stored.

     While the address (or key) is being typed, the server is asked quietly
     what models it serves, half a second after the typing stops, to fill the
     model field's suggestions. A failure says nothing: the user is mid-edit. -->
<script lang="ts">
    import {
        acknowledgement,
        classifyUrl,
        defaultTier,
        DISCOVER_DEBOUNCE_MS,
        discoverInput,
        draftFrom,
        draftNetwork,
        emptyDraft,
        isProfileId,
        KIND_LABELS,
        LEAVES_MACHINE,
        providerName,
        takesUrl,
        TIER_HELP,
        TIER_LABELS,
        uniqueId,
        urlPlaceholder,
        validToolRounds,
        warningNeeded,
        type ProfileDraft,
    } from "../profiles";
    import {isNative} from "#ui/native/detect.js";
    import {MAX_TOOL_ROUNDS_DEFAULT, MAX_TOOL_ROUNDS_LIMIT, PROVIDER_KINDS, TIERS, type DiscoverInput, type WireDiscovery, type WireProfile} from "../types";

    // In the iOS app the model server is another machine on the network.
    const onDevice = isNative();

    let {
        saved,
        taken,
        keychain,
        models = [],
        onSave,
        onCancel,
        onRemoveKey,
        onDiscover,
    }: {
        /** The profile being edited, or null for a new one. */
        saved: WireProfile | null;
        /** Ids already in use. */
        taken: readonly string[];
        keychain: boolean;
        /** Models the last check found, offered as suggestions. */
        models?: readonly string[];
        /** Save; resolves to the engine's refusal, or null when saved. */
        onSave: (draft: ProfileDraft, acknowledge: "read" | "propose" | undefined, key: string) => Promise<string | null>;
        onCancel: () => void;
        onRemoveKey?: () => Promise<string | null>;
        /** Ask a server what it serves, before anything is saved. */
        onDiscover?: (input: DiscoverInput) => Promise<WireDiscovery>;
    } = $props();

    // Seeded once from the profile being edited; the panel remounts this per profile.
    // svelte-ignore state_referenced_locally
    let draft = $state<ProfileDraft>(saved === null ? emptyDraft() : draftFrom(saved));
    let key = $state("");
    // svelte-ignore state_referenced_locally
    let idEdited = $state(saved !== null);
    // svelte-ignore state_referenced_locally
    let accessTouched = $state(saved !== null);
    let saving = $state(false);
    let error = $state<string | null>(null);
    /** The warning showing, if any. */
    let warning = $state<"read" | "propose" | null>(null);
    /** The engine asked for an acknowledgement we didn't predict. */
    let forced = $state(false);

    const isNew = $derived(saved === null);
    const network = $derived(draftNetwork(draft));
    const urlNetwork = $derived(takesUrl(draft.kind) ? classifyUrl(draft.url, false) : null);
    const provider = $derived(providerName(draft));
    const needsKey = $derived(!takesUrl(draft.kind));
    const fieldId = `ai-profile-${Math.random().toString(36).slice(2, 8)}`;

    /** What the server said while editing, if it answered with models. */
    let found = $state.raw<readonly string[] | null>(null);
    /** Bumped per request, so only the newest answer lands. */
    let discoverTicket = 0;
    // Compared as text: a keystroke in the model or name field makes a new
    // draft but the same request, and must not re-ask.
    const discoverBody = $derived.by(() => {
        if (onDiscover === undefined) return null;
        const input = discoverInput(draft, key, saved);
        return input === null ? null : JSON.stringify(input);
    });
    $effect(() => {
        const body = discoverBody;
        discoverTicket += 1;
        const ticket = discoverTicket;
        if (body === null || onDiscover === undefined) {
            found = null;
            return;
        }
        const ask = onDiscover;
        const timer = setTimeout(() => {
            ask(JSON.parse(body) as DiscoverInput).then(
                (answer) => {
                    if (ticket !== discoverTicket) return;
                    found = answer.reachable && answer.checked && answer.models.length > 0 ? answer.models : null;
                },
                () => {
                    if (ticket === discoverTicket) found = null;
                }
            );
        }, DISCOVER_DEBOUNCE_MS);
        return () => clearTimeout(timer);
    });
    const suggestions = $derived(found ?? models);

    function retier(): void {
        if (!accessTouched) draft.access = defaultTier(draftNetwork(draft));
    }
    function onName(): void {
        if (!idEdited) draft.id = uniqueId(draft.name, taken);
    }

    function problem(): string | null {
        if (draft.name.trim() === "") return "Give the profile a name.";
        if (!isProfileId(draft.id)) return "The id is 1 to 32 lowercase letters, digits or dashes, starting with a letter or digit.";
        if (isNew && taken.includes(draft.id)) return "Another profile already has this id.";
        if (takesUrl(draft.kind) && draft.url.trim() === "") return `Enter the server's address, for example ${urlPlaceholder(draft.kind, onDevice)}.`;
        if (draft.model.trim() === "") return "Enter the model's name.";
        if (!validToolRounds(draft.maxToolRounds)) return `Tool rounds is a whole number from 0 to ${MAX_TOOL_ROUNDS_LIMIT}.`;
        return null;
    }

    async function save(accepted = false): Promise<void> {
        error = problem();
        if (error !== null) return;
        // Once the engine has said this is a third-party service, believe it over our guess.
        const net = forced ? "hosted" : network;
        if (!accepted && warningNeeded(draft, saved, net) !== null) {
            warning = "read";
            return;
        }
        warning = null;
        saving = true;
        try {
            const acknowledge = accepted ? (draft.access === "help" ? undefined : draft.access) : acknowledgement(draft, net);
            const refusal = await onSave($state.snapshot(draft), acknowledge, key.trim());
            if (refusal !== null && /acknowledgeAccess/.test(refusal) && !accepted) {
                // The engine sees a third-party service where we predicted a local one.
                forced = true;
                warning = "read";
                return;
            }
            error = refusal;
            if (refusal === null) key = "";
        } finally {
            saving = false;
        }
    }

    function acceptRead(): void {
        if (draft.access === "propose") warning = "propose";
        else void save(true);
    }

    async function removeKey(): Promise<void> {
        if (onRemoveKey === undefined) return;
        error = await onRemoveKey();
    }
</script>

<form
    class="flex flex-col gap-3 rounded-box border border-base-content/15 p-3"
    data-testid="ai-profile-editor"
    novalidate
    onsubmit={(event) => {
        event.preventDefault();
        void save();
    }}
>
    <h3 class="font-semibold">{isNew ? "New profile" : `Edit ${saved?.name ?? "profile"}`}</h3>

    <div class="grid gap-3 sm:grid-cols-2">
        <label class="flex flex-col gap-1">
            <span class="text-sm">Name</span>
            <input class="input input-sm" bind:value={draft.name} oninput={onName} placeholder="Qwen on this Mac" data-testid="ai-name" />
        </label>
        <label class="flex flex-col gap-1">
            <span class="text-sm">Id</span>
            <input
                class="input font-mono input-sm {isProfileId(draft.id) || draft.id === '' ? '' : 'input-error'}"
                bind:value={draft.id}
                oninput={() => (idEdited = true)}
                readonly={!isNew}
                spellcheck="false"
                data-testid="ai-id"
            />
            <span class="text-xs text-muted">
                {isNew ? "How ledgeline.toml names this profile. Can't be changed later." : "How ledgeline.toml names this profile."}
            </span>
        </label>

        <label class="flex flex-col gap-1">
            <span class="text-sm">Kind</span>
            <select class="select select-sm" bind:value={draft.kind} onchange={retier} data-testid="ai-kind">
                {#each PROVIDER_KINDS as kind (kind)}
                    <option value={kind}>{KIND_LABELS[kind]}</option>
                {/each}
            </select>
        </label>

        {#if takesUrl(draft.kind)}
            <label class="flex flex-col gap-1">
                <span class="text-sm">Server address</span>
                <input
                    class="input font-mono input-sm"
                    bind:value={draft.url}
                    oninput={retier}
                    placeholder={urlPlaceholder(draft.kind, onDevice)}
                    spellcheck="false"
                    autocomplete="off"
                    data-testid="ai-url"
                />
            </label>
        {/if}

        <label class="flex flex-col gap-1">
            <span class="text-sm">Model</span>
            <input
                class="input font-mono input-sm"
                bind:value={draft.model}
                list="{fieldId}-models"
                spellcheck="false"
                autocomplete="off"
                data-testid="ai-model"
            />
            {#if suggestions.length > 0}
                <datalist id="{fieldId}-models">
                    {#each suggestions as model (model)}<option value={model}></option>{/each}
                </datalist>
            {/if}
            {#if found !== null}
                <span class="text-xs text-muted" data-testid="ai-discovered">Found {found.length} {found.length === 1 ? "model" : "models"}.</span>
            {/if}
        </label>

        <label class="flex flex-col gap-1">
            <span class="text-sm">Tool rounds</span>
            <input
                type="number"
                class="input input-sm {validToolRounds(draft.maxToolRounds) ? '' : 'input-error'}"
                bind:value={draft.maxToolRounds}
                min="0"
                max={MAX_TOOL_ROUNDS_LIMIT}
                step="1"
                placeholder={String(MAX_TOOL_ROUNDS_DEFAULT)}
                data-testid="ai-tool-rounds"
            />
            <span class="text-xs text-muted">How many lookups (docs, your books) one answer may make. 0 is plain chat from the model's own knowledge.</span>
        </label>
    </div>

    {#if network === "local"}
        <p class="text-sm" data-testid="ai-network">This server is on your network.</p>
    {:else if network === "hosted"}
        <p class="text-sm" data-testid="ai-network">
            <span class="badge badge-outline badge-sm badge-warning">third party</span> This is a third-party service: your messages leave this machine.
        </p>
    {/if}

    {#if takesUrl(draft.kind) && (urlNetwork === "hosted" || draft.markedLocal)}
        <label class="flex items-start gap-2">
            <input type="checkbox" class="checkbox mt-0.5 checkbox-sm" bind:checked={draft.markedLocal} onchange={retier} data-testid="ai-marked-local" />
            <span class="flex flex-col">
                <span class="text-sm">This is my own server</span>
                <span class="text-xs text-muted">
                    Treat it like a server on your network, though its address is public. Only tick this for a server you run yourself: the assistant may then
                    read your books through it without the third-party warnings.
                </span>
            </span>
        </label>
    {/if}

    <fieldset class="flex flex-col gap-1">
        <legend class="mb-1 text-sm">What the assistant may do</legend>
        {#each TIERS as tier (tier)}
            <label class="flex items-start gap-2">
                <input
                    type="radio"
                    class="radio mt-0.5 radio-sm"
                    name="{fieldId}-access"
                    value={tier}
                    bind:group={draft.access}
                    onchange={() => (accessTouched = true)}
                    data-testid="ai-access-{tier}"
                />
                <span class="text-sm"><span class="font-medium">{TIER_LABELS[tier]}.</span> {TIER_HELP[tier]}</span>
            </label>
        {/each}
        {#if network === "hosted" && draft.access !== "help"}
            <p class="text-xs text-muted">A model on this computer or your network keeps your books on your machine.</p>
        {/if}
    </fieldset>

    <div class="flex flex-col gap-1">
        <label class="flex flex-col gap-1">
            <span class="text-sm">API key{needsKey ? "" : " (optional)"}</span>
            <input
                type="password"
                class="input font-mono input-sm"
                bind:value={key}
                autocomplete="off"
                spellcheck="false"
                disabled={!keychain}
                placeholder={saved?.hasKey === true ? "Saved. Enter a new key to replace it." : ""}
                data-testid="ai-key"
            />
        </label>
        {#if !keychain}
            <p class="text-xs text-muted">API keys can't be stored on this computer, so services that need one won't work here.</p>
        {:else if saved?.hasKey === true && onRemoveKey !== undefined}
            <p class="flex items-center gap-2 text-xs text-muted">
                A key is saved in the keychain.
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => void removeKey()} data-testid="ai-remove-key">Remove key</button>
            </p>
        {:else}
            <p class="text-xs text-muted">Kept in the keychain, never shown again.</p>
        {/if}
    </div>

    {#if warning === "read"}
        <div class="alert flex flex-col items-start alert-warning" role="alert" data-testid="ai-warning-read">
            <p>
                {provider} is a third-party service. With {TIER_LABELS[draft.access]} access, the {LEAVES_MACHINE} are sent to it, and its own data retention policy
                applies.
            </p>
            <div class="flex gap-2">
                <button type="button" class="btn btn-sm" onclick={acceptRead} data-testid="ai-accept-read">
                    {draft.access === "propose" ? "Continue" : "Allow read access"}
                </button>
                <button type="button" class="btn btn-ghost btn-sm" onclick={() => (warning = null)}>Cancel</button>
            </div>
        </div>
    {:else if warning === "propose"}
        <div class="alert flex flex-col items-start alert-error" role="alert" data-testid="ai-warning-propose">
            <p class="font-semibold">A third party's model would choose edits to your books.</p>
            <p>
                Every change still waits for your approval, but proposals mean {provider} reads whatever it needs to write them. For changes, a model on this computer
                or your network is the safer choice.
            </p>
            <div class="flex flex-wrap gap-2">
                <button type="button" class="btn btn-sm" onclick={() => void save(true)} data-testid="ai-accept-propose">Allow proposals</button>
                <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onclick={() => {
                        draft.access = "read";
                        void save(true);
                    }}
                >
                    Use Read instead
                </button>
                <button type="button" class="btn btn-ghost btn-sm" onclick={() => (warning = null)}>Cancel</button>
            </div>
        </div>
    {/if}

    {#if error !== null}
        <p class="text-sm text-error-text" role="alert" data-testid="ai-editor-error">{error}</p>
    {/if}

    <div class="flex gap-2">
        <button type="submit" class="btn btn-primary btn-sm" disabled={saving || warning !== null} data-testid="ai-save">
            {isNew ? "Add profile" : "Save"}
        </button>
        <button type="button" class="btn btn-ghost btn-sm" onclick={onCancel}>Cancel</button>
    </div>
</form>
