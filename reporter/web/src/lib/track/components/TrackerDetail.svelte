<!-- A tracker's detail: by day, week, month or year (`D` `W`
     `M` `Y`), its summary, trend, goal, streaks and calendar as reporter-
     core draws them (the same blocks "Save as report" writes, `S`), its
     goals (`G`; several periods stack, and say so), and its recent entries.
     It logs like its card: `space` checks off, `i` types a value.
     `T` (or a row's "Use as template…") makes a recent entry a template.
     `Escape` goes back to Metrics. -->
<script lang="ts">
    import {untrack} from "svelte";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import ActionButton from "#lib/components/ActionButton.svelte";
    import {provideActions} from "#lib/keys/registry.svelte.js";
    import {fetchDetail, setGoal} from "../api.js";
    import {track} from "../store.svelte.js";
    import {csvNote, noTemplate, withUnit} from "../format.js";
    import {GOAL_PERIODS, type Detail, type Interval} from "../types.js";
    import LogControls from "./LogControls.svelte";
    import SaveReportDialog from "./SaveReportDialog.svelte";
    import UseTemplateDialog from "./UseTemplateDialog.svelte";

    let {
        journal,
        account,
        interval,
        onInterval,
        onBack,
    }: {journal: string; account: string; interval: Interval; onInterval: (i: Interval) => void; onBack: () => void} = $props();

    let detail = $state<Detail | null>(null);
    let error = $state<string | null>(null);
    let width = $state(720);
    let goalPeriod = $state<string>("weekly");
    let goalAmount = $state("");
    let goalInput = $state<HTMLInputElement | null>(null);
    let goalError = $state<string | null>(null);
    let goalWarning = $state<string | null>(null);
    let saveOpen = $state(false);
    /** "Use as template…" open, at this entry. */
    let templateAt = $state<number | null>(null);

    /** Numbers the reads: only the latest one's answer is shown. */
    let loadSeq = 0;

    async function load(): Promise<void> {
        const seq = ++loadSeq;
        try {
            const loaded = await fetchDetail(journal, account, interval, track.today(), Math.round(width));
            if (seq !== loadSeq) return;
            detail = loaded;
            goalWarning = loaded.tracker.goalWarning;
            error = null;
        } catch (e) {
            if (seq !== loadSeq) return;
            error = e instanceof Error ? e.message : String(e);
        }
    }

    // Reload on a new tracker, interval, or anything the Today list reloaded for.
    $effect(() => {
        void [journal, account, interval, track.list];
        untrack(() => void load());
    });

    async function writeGoal(period: string, amount: string | null): Promise<void> {
        goalError = null;
        try {
            const written = await setGoal(journal, account, period, amount);
            goalWarning = written.warning;
            if (amount !== null) goalAmount = "";
            await track.load();
        } catch (e) {
            goalError = e instanceof Error ? e.message : String(e);
        }
    }

    const tracker = $derived(detail?.tracker ?? null);
    const isLevel = $derived(tracker?.kind === "level");

    const dialogOpen = (): boolean => saveOpen || templateAt !== null;

    provideActions({
        "track-back": {run: () => onBack(), enabled: () => !dialogOpen()},
        "track-check": {
            run: (keys) => {
                if (keys === " " && activateFocused()) return;
                void track.check(tracker);
            },
            enabled: () => tracker !== null && !dialogOpen(),
        },
        "track-input": {run: () => (track.focusInput += 1), enabled: () => tracker !== null && tracker.kind !== "check" && !dialogOpen()},
        "track-day": {run: () => onInterval("D")},
        "track-week": {run: () => onInterval("W")},
        "track-month": {run: () => onInterval("M")},
        "track-year": {run: () => onInterval("Y")},
        "track-goal": {run: () => goalInput?.focus(), enabled: () => detail !== null && !isLevel},
        "track-save-report": {run: () => (saveOpen = true), enabled: () => detail !== null && !dialogOpen()},
        "track-use-template": {
            run: () => (templateAt = Math.max(0, detail?.entries.findIndex((e) => noTemplate(e) === null) ?? 0)),
            enabled: () => detail !== null && detail.entries.some((e) => noTemplate(e) === null) && !dialogOpen(),
        },
        "track-undo": {run: () => void track.undoLast(), enabled: () => track.undos.length > 0},
        "track-new": {run: () => (track.newOpen = true)},
    });

    const INTERVALS: {id: Interval; action: "track-day" | "track-week" | "track-month" | "track-year"; label: string}[] = [
        {id: "D", action: "track-day", label: "Day"},
        {id: "W", action: "track-week", label: "Week"},
        {id: "M", action: "track-month", label: "Month"},
        {id: "Y", action: "track-year", label: "Year"},
    ];
</script>

<section class="flex min-h-0 flex-1 flex-col gap-4 overflow-auto p-4" aria-label="Tracker detail" data-testid="tracker-detail" bind:clientWidth={width}>
    <div class="flex flex-wrap items-center gap-2">
        <ActionButton action="track-back" class="btn btn-ghost btn-sm">← Metrics</ActionButton>
        <h2 class="mr-auto truncate text-lg font-semibold" title={account}>{account}</h2>
        <div class="join" role="group" aria-label="Show by">
            {#each INTERVALS as i (i.id)}
                <ActionButton action={i.action} class="btn join-item btn-sm {interval === i.id ? 'btn-primary' : ''}" pressed={interval === i.id}>
                    {i.label}
                </ActionButton>
            {/each}
        </div>
        <ActionButton action="track-use-template" class="btn btn-sm">Use as template…</ActionButton>
        <ActionButton action="track-save-report" class="btn btn-sm" />
    </div>
    {#if error !== null}
        <p class="text-error" role="alert">{error}</p>
    {:else if detail === null || tracker === null}
        <p class="text-base-content/60">Loading…</p>
    {:else}
        <p class="text-sm text-base-content/70">
            A {tracker.kind} tracker{tracker.unit ? ` in ${tracker.unit}` : ""}, {tracker.source}{tracker.sourceNote ? ` (${tracker.sourceNote})` : ""}; {tracker.entries}
            {tracker.entries === 1 ? "entry" : "entries"}.
        </p>
        {#if detail.notice !== null}<p class="text-xs text-base-content/60">{detail.notice}</p>{/if}

        <section class="max-w-xl rounded-box border border-base-300 p-3" aria-label="Log" data-testid="detail-log">
            <h3 class="text-sm font-semibold">Log for today</h3>
            <LogControls {tracker} active={true} />
        </section>

        <div class="grid grid-cols-1 gap-4 lg:grid-cols-2">
            {#each detail.blocks.filter((b) => b.title !== "Recent entries") as block (block.id)}
                <figure class="rounded-box border border-base-300 p-3" data-testid="detail-block" data-title={block.title}>
                    <figcaption class="mb-2 text-sm font-semibold">{block.title}</figcaption>
                    {#if block.error !== null}
                        <p class="text-sm text-error">{block.error}</p>
                    {:else if block.svg !== null}
                        <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's SVG: no script, handler or url(), journal text escaped -->
                        <div class="lr-expand-chart">{@html block.svg}</div>
                    {:else if block.html !== null}
                        <!-- eslint-disable-next-line svelte/no-at-html-tags -- reporter-core's sanitised table HTML -->
                        <div class="lr-contained overflow-x-auto">{@html block.html}</div>
                    {/if}
                </figure>
            {/each}
        </div>

        <section class="rounded-box border border-base-300 p-3" aria-label="Goals" data-testid="goals">
            <h3 class="mb-2 text-sm font-semibold">Goals</h3>
            {#if isLevel}
                {#if tracker.target !== null}
                    <p class="text-sm">
                        Target {withUnit(tracker.target.value, tracker.unit)}. <span class="text-base-content/60">{tracker.target.note}.</span>
                    </p>
                {:else}
                    <p class="text-sm text-base-content/70">A level has a target (<code>target:</code>, set in Accounts), not a goal per period.</p>
                {/if}
            {:else}
                {#if tracker.goals.length === 0}<p class="text-sm text-base-content/70">
                        No goal yet. A goal is an hledger budget (<code>~ weekly</code>).
                    </p>{/if}
                <ul class="mb-2 flex flex-col gap-1">
                    {#each tracker.goals as goal (goal.period)}
                        <li class="flex items-center gap-2 text-sm" data-testid="goal">
                            <span class="w-28">{goal.period}</span>
                            <span class="tabular-nums">{withUnit(goal.amount, goal.unit)}</span>
                            {#if goal.editable}
                                <button type="button" class="btn btn-ghost btn-xs" data-control onclick={() => void writeGoal(goal.period, null)}>
                                    Remove
                                </button>
                            {/if}
                        </li>
                    {/each}
                </ul>
                {#if goalWarning !== null}<p class="mb-2 alert py-1 text-sm alert-warning" role="status" data-testid="goal-warning">{goalWarning}</p>{/if}
                <form
                    class="flex flex-wrap items-center gap-2"
                    onsubmit={(event) => {
                        event.preventDefault();
                        if (goalAmount.trim() !== "") void writeGoal(goalPeriod, goalAmount);
                    }}
                >
                    <select class="select w-36 select-sm" aria-label="Goal period" bind:value={goalPeriod} data-testid="goal-period">
                        {#each GOAL_PERIODS as period (period)}<option value={period}>{period}</option>{/each}
                    </select>
                    <input
                        bind:this={goalInput}
                        class="input w-28 input-sm"
                        inputmode="decimal"
                        aria-label="Goal amount"
                        placeholder={tracker.unit ?? "amount"}
                        bind:value={goalAmount}
                        data-testid="goal-amount"
                    />
                    <button type="submit" class="btn btn-sm" data-control>Set goal</button>
                    {#if goalError !== null}<span class="text-sm text-error" role="alert">{goalError}</span>{/if}
                </form>
                <p class="mt-1 text-xs text-base-content/60">
                    Setting a period that already has a goal changes it. Goals of different periods add up in hledger.
                </p>
            {/if}
        </section>

        <section class="rounded-box border border-base-300 p-3" aria-label="Recent entries">
            <h3 class="mb-2 text-sm font-semibold">Recent entries</h3>
            {#if detail.entries.length === 0}
                <p class="text-sm text-base-content/70">Nothing logged yet.</p>
            {:else}
                <div class="overflow-x-auto">
                    <table class="table table-sm" data-testid="entries">
                        <thead>
                            <tr>
                                <th>Date</th><th class="text-right">Value</th><th>Note</th><th>Tags</th><th>File</th><th>
                                    <span class="sr-only">Actions</span>
                                </th>
                            </tr>
                        </thead>
                        <tbody>
                            {#each detail.entries as entry, i (i)}
                                <tr>
                                    <td class="tabular-nums">{entry.date}</td>
                                    <td class="text-right tabular-nums">{withUnit(entry.value, entry.unit)}</td>
                                    <td>{entry.note}</td>
                                    <td>{entry.tags.map((t) => `${t.name}:${t.value}`).join(" ")}</td>
                                    <td class="text-base-content/60">
                                        {entry.file}:{entry.line}
                                        {#if csvNote(entry) !== null}
                                            <span class="badge border-dashed badge-ghost badge-sm italic" title={csvNote(entry)} data-testid="csv-badge">
                                                csv<span class="sr-only">. {csvNote(entry)}</span>
                                            </span>
                                        {/if}
                                    </td>
                                    <td>
                                        {#if noTemplate(entry) === null}
                                            <button
                                                type="button"
                                                class="btn btn-ghost btn-xs"
                                                data-control
                                                onclick={() => (templateAt = i)}
                                                title="Use this entry as a template (T)"
                                                data-testid="entry-use-template"
                                            >
                                                Use as template…
                                            </button>
                                        {/if}
                                    </td>
                                </tr>
                            {/each}
                        </tbody>
                    </table>
                </div>
            {/if}
        </section>
    {/if}
</section>

{#if saveOpen && detail !== null}
    <SaveReportDialog {journal} {account} {interval} name={detail.name} onClose={() => (saveOpen = false)} />
{/if}
{#if templateAt !== null && detail !== null}
    <UseTemplateDialog {journal} entries={detail.entries} start={templateAt} onClose={() => (templateAt = null)} />
{/if}
