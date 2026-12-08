<!-- The Source tab (plan 57 §7): the structured builder, two-way synced with
     the raw source. A builder change asks the server to write the source
     (and judge it with the validator `check` uses); a raw edit re-reads the
     builder from it. Errors show under the raw field. -->
<script lang="ts">
    import {joinTerms, splitTerms} from "#lib/editor/body.js";
    import {editor, type BlockDraft} from "#lib/editor/editor.svelte.js";
    import type {SourceForm} from "#lib/editor/types.js";

    let {draft}: {draft: BlockDraft} = $props();

    const uid = $props.id();
    const schema = $derived(editor.schema);
    const form = $derived(draft.form);
    const command = $derived(schema?.commands.find((c) => c.name === form?.command) ?? null);
    const takes = (flag: string): boolean => command?.flags.includes(flag) ?? false;

    function change(patch: Partial<SourceForm>): void {
        if (form === null) return;
        void draft.applyForm({...form, ...patch});
    }
    const text = (value: string): string | null => (value.trim() === "" ? null : value.trim());
    const inputValue = (event: Event): string => (event.currentTarget as HTMLInputElement | HTMLSelectElement).value;
    const checked = (event: Event): boolean => (event.currentTarget as HTMLInputElement).checked;
</script>

<div class="flex flex-col gap-3 text-sm" data-testid="source-builder">
    {#if form === null}
        <p class="rounded bg-base-200 p-2 text-base-content/70">Fix the source below to use the builder.</p>
    {:else}
        <fieldset class="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <label class="flex flex-col gap-1 sm:col-span-2">
                <span>Command</span>
                <select class="select w-full select-sm" data-testid="builder-command" value={form.command} onchange={(e) => change({command: inputValue(e)})}>
                    {#if schema !== null}
                        <optgroup label="hledger">
                            {#each schema.commands.filter((c) => !c.native) as c (c.name)}<option value={c.name}>{c.alias ?? c.name} — {c.label}</option>{/each}
                        </optgroup>
                        <optgroup label="Reporter">
                            {#each schema.commands.filter((c) => c.native) as c (c.name)}<option value={c.name}>{c.name} — {c.label}</option>{/each}
                        </optgroup>
                    {/if}
                </select>
            </label>
            <label class="flex flex-col gap-1 sm:col-span-2">
                <span>Accounts</span>
                <input
                    class="input w-full input-sm"
                    data-testid="builder-accounts"
                    placeholder="expenses fitness:run"
                    value={joinTerms(form.accounts)}
                    onchange={(e) => change({accounts: splitTerms(inputValue(e))})}
                />
            </label>
            <label class="flex flex-col gap-1">
                <span>Period</span>
                <input
                    class="input input-sm"
                    list="{uid}-periods"
                    data-testid="builder-period"
                    value={form.period ?? ""}
                    onchange={(e) => change({period: text(inputValue(e))})}
                />
            </label>
            <label class="flex flex-col gap-1">
                <span>Interval</span>
                <select
                    class="select select-sm"
                    data-testid="builder-interval"
                    value={form.interval ?? ""}
                    onchange={(e) => change({interval: text(inputValue(e))})}
                >
                    <option value="">None</option>
                    {#each schema?.intervals ?? [] as interval (interval)}<option value={interval}>{interval}</option>{/each}
                </select>
            </label>
            <label class="flex flex-col gap-1">
                <span>From</span>
                <input
                    class="input input-sm"
                    list="{uid}-begins"
                    data-testid="builder-begin"
                    value={form.begin ?? ""}
                    onchange={(e) => change({begin: text(inputValue(e))})}
                />
            </label>
            <label class="flex flex-col gap-1">
                <span>To (exclusive)</span>
                <input class="input input-sm" data-testid="builder-end" value={form.end ?? ""} onchange={(e) => change({end: text(inputValue(e))})} />
            </label>
            {#if takes("pivot")}
                <label class="flex flex-col gap-1">
                    <span>Pivot by</span>
                    <input
                        class="input input-sm"
                        list="{uid}-pivots"
                        data-testid="builder-pivot"
                        value={form.pivot ?? ""}
                        onchange={(e) => change({pivot: text(inputValue(e))})}
                    />
                </label>
            {/if}
            {#if takes("depth")}
                <label class="flex flex-col gap-1">
                    <span>Depth</span>
                    <input class="input input-sm" data-testid="builder-depth" value={form.depth ?? ""} onchange={(e) => change({depth: text(inputValue(e))})} />
                </label>
            {/if}
            <label class="flex flex-col gap-1 sm:col-span-2">
                <span>Filters <span class="text-base-content/60">(tag:, desc:, payee:, amt:, not: …)</span></span>
                <input
                    class="input w-full input-sm"
                    data-testid="builder-filters"
                    value={joinTerms(form.filters)}
                    onchange={(e) => change({filters: splitTerms(inputValue(e))})}
                />
            </label>
            {#if takes("cost")}
                <label class="flex flex-col gap-1">
                    <span>Valuation</span>
                    <select
                        class="select select-sm"
                        data-testid="builder-valuation"
                        value={form.valuation ?? ""}
                        onchange={(e) => change({valuation: text(inputValue(e))})}
                    >
                        <option value="">As recorded</option>
                        <option value="cost">At cost (-B)</option>
                        <option value="market">At market value (-V)</option>
                        <option value="exchange">In a commodity (-X)</option>
                        <option value="value">--value=…</option>
                    </select>
                </label>
                {#if form.valuation === "exchange" || form.valuation === "value"}
                    <label class="flex flex-col gap-1">
                        <span>{form.valuation === "exchange" ? "Commodity" : "Value"}</span>
                        <input class="input input-sm" value={form.valuationArg ?? ""} onchange={(e) => change({valuationArg: text(inputValue(e))})} />
                    </label>
                {/if}
            {/if}
            {#if takes("by")}
                <label class="flex flex-col gap-1">
                    <span>Group by</span>
                    <select class="select select-sm" value={form.by ?? ""} onchange={(e) => change({by: text(inputValue(e))})}>
                        <option value="">The usual party</option>
                        <option value="customer">customer</option>
                        <option value="vendor">vendor</option>
                    </select>
                </label>
            {/if}
            {#if takes("buckets")}
                <label class="flex flex-col gap-1">
                    <span>Buckets (days)</span>
                    <input class="input input-sm" placeholder="30,60,90" value={form.buckets ?? ""} onchange={(e) => change({buckets: text(inputValue(e))})} />
                </label>
            {/if}
        </fieldset>
        <div class="flex flex-wrap gap-4">
            {#if takes("budget")}
                <label class="flex items-center gap-2">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        data-testid="builder-budget"
                        checked={form.budget}
                        onchange={(e) => change({budget: checked(e)})}
                    /> Budget (goals)
                </label>
            {/if}
            {#if takes("count")}
                <label class="flex items-center gap-2">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        data-testid="builder-count"
                        checked={form.count}
                        onchange={(e) => change({count: checked(e)})}
                    /> Count postings
                </label>
            {/if}
            {#if takes("historical")}
                <label class="flex items-center gap-2">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        data-testid="builder-historical"
                        checked={form.historical}
                        onchange={(e) => change({historical: checked(e)})}
                    /> Historical balances (-H)
                </label>
            {/if}
            {#if takes("detail")}
                <label class="flex items-center gap-2">
                    <input type="checkbox" class="checkbox checkbox-sm" checked={form.detail} onchange={(e) => change({detail: checked(e)})} /> One row per item
                </label>
            {/if}
        </div>
        {#if form.other.length > 0}
            <p class="text-base-content/70">Other flags, kept as written: <code>{form.other.join(" ")}</code></p>
        {/if}
    {/if}
    {#if draft.argsFiles.length > 0}
        <p class="rounded bg-info/10 p-2" role="note" data-testid="args-note">
            Arguments come from {draft.argsFiles.map((f) => `@${f}`).join(", ")}. Changing the builder writes them into the block instead; when you save,
            Reporter removes the file if nothing else in the folder uses it.
        </p>
    {/if}

    <label class="flex flex-col gap-1">
        <span>Source</span>
        <textarea
            class="textarea w-full font-mono textarea-sm"
            rows="2"
            spellcheck="false"
            data-testid="raw-source"
            aria-describedby="{uid}-error"
            aria-invalid={draft.sourceError !== null}
            value={draft.source}
            oninput={(e) => draft.setSource((e.currentTarget as HTMLTextAreaElement).value)}></textarea>
    </label>
    <p id="{uid}-error" class="min-h-5 text-error" role="alert" data-testid="source-error">{draft.sourceError ?? ""}</p>
    {#each draft.warnings as warning (warning)}<p class="text-xs text-warning">{warning}</p>{/each}

    <datalist id="{uid}-periods">
        {#each schema?.periods ?? [] as p (p)}<option value={p}></option>{/each}
    </datalist>
    <datalist id="{uid}-begins">
        {#each schema?.begins ?? [] as p (p)}<option value={p}></option>{/each}
    </datalist>
    <datalist id="{uid}-pivots">
        {#each [...new Set([...(editor.pivots?.fields ?? []), ...(editor.pivots?.tags ?? [])])] as p (p)}<option value={p}></option>{/each}
    </datalist>
</div>
