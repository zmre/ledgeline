<!-- Choosing what the Custom tab shows: a report, from those in the books'
     folder or (in the desktop app) the file picker, then one of its blocks by
     title, with a preview. The blocks are radio buttons, so the arrow keys move
     through them and the preview follows; Enter shows the one picked. -->
<script lang="ts">
    import {tick, untrack} from "svelte";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {classify} from "#lib/api/editFailure.js";
    import {LedgelineApi} from "#lib/api/native.js";
    import {createResource} from "#lib/stores/resource.svelte.js";
    import {
        decodeBrowsedReport,
        decodeChosen,
        decodeReportBlock,
        decodeReportBlocks,
        decodeReportList,
        type ListedReport,
        type ReportBlock,
        type ReportBlocks,
        type ReportList,
        type ShownReport,
    } from "./customReport";
    import {measuredWidth} from "./measuredWidth.svelte";
    import ReportBlockView from "./ReportBlockView.svelte";
    import ReporterLink from "./ReporterLink.svelte";
    import ReportProblem from "./ReportProblem.svelte";

    interface Props {
        serverUrl: string;
        /** What the tab shows now: the chooser opens on its report. */
        shown: ShownReport | null;
        /** Whether a report can be picked from anywhere (the desktop app). */
        canBrowse: boolean;
        /** Something was chosen; `kept` says why it lasts only for this session, when it does. */
        onChosen: (kept: string | null) => void;
        onClose: () => void;
    }

    let {serverUrl, shown, canBrowse, onChosen, onClose}: Props = $props();

    /** The system's file picker waits on a person. */
    const PICKER_TIMEOUT_MS = 10 * 60_000;
    /** With more reports than this, a field to find one. */
    const FIND_FROM = 9;

    const api = (): LedgelineApi => new LedgelineApi(serverUrl);

    const list = createResource<Record<string, never>, ReportList>(async () => decodeReportList(await api().customReports()));
    const contents = createResource<{report: string}, ReportBlocks>(async (_, {report}) => decodeReportBlocks(await api().customReportBlocks(report)));
    const preview = createResource<{report: string; index: number; width: number}, ReportBlock>(async (_, {report, index, width}) =>
        decodeReportBlock(await api().previewCustomReport(report, index, width))
    );

    let dialog = $state<HTMLElement>();
    let pane = $state<HTMLElement>();
    let report = $state<ListedReport | null>(null);
    let index = $state<number | null>(null);
    let find = $state("");
    let busy = $state<"browse" | "choose" | null>(null);
    let failure = $state<string | null>(null);

    const width = measuredWidth(() => pane);

    const found = $derived.by(() => {
        const word = find.trim().toLowerCase();
        const reports = list.value?.reports ?? [];
        return word === "" ? reports : reports.filter((r) => `${r.title}\n${r.file}`.toLowerCase().includes(word));
    });
    const blocks = $derived(report !== null && contents.query?.report === report.id ? (contents.value?.blocks ?? null) : null);
    /** The held preview, while it is of this report: dimmed when it isn't the block picked. */
    const drawn = $derived(report !== null && preview.query?.report === report.id ? preview.value : null);
    const drawnIsPicked = $derived(preview.query?.index === index && preview.status === "ready");

    async function focusOn(selector: string): Promise<void> {
        await tick();
        dialog?.querySelector<HTMLElement>(selector)?.focus();
    }

    /** Open `next`, on the block called `title` when it has one. */
    async function open(next: ListedReport, title: string | null = null): Promise<void> {
        report = next;
        index = null;
        failure = null;
        await contents.load(serverUrl, {report: next.id});
        if (report?.id !== next.id || contents.status !== "ready") return;
        const choices = contents.value?.blocks ?? [];
        index = (choices.find((block) => block.title === title) ?? choices[0])?.index ?? null;
        await focusOn("input[type=radio]:checked");
    }

    function back(): void {
        const from = report?.id;
        report = null;
        failure = null;
        void focusOn(`[data-report="${from}"]`);
    }

    async function browse(): Promise<void> {
        if (busy !== null) return;
        busy = "browse";
        failure = null;
        try {
            const picked = decodeBrowsedReport(await new LedgelineApi(serverUrl, {timeoutMs: PICKER_TIMEOUT_MS}).browseCustomReport());
            if (picked !== null) void open(picked);
        } catch (cause) {
            failure = classify(cause).message;
        } finally {
            busy = null;
        }
    }

    async function choose(event: SubmitEvent): Promise<void> {
        event.preventDefault();
        if (report === null || index === null || busy !== null) return;
        busy = "choose";
        failure = null;
        try {
            onChosen(decodeChosen(await api().chooseCustomReport(report.id, index)));
        } catch (cause) {
            failure = classify(cause).message;
        } finally {
            busy = null;
        }
    }

    // Once, on opening: the reports, and the one on screen already open.
    $effect(() => {
        untrack(async () => {
            await list.load(serverUrl, {});
            const now = list.value?.reports.find((r) => r.file === shown?.file);
            if (now !== undefined && report === null) await open(now, shown?.title);
            else await focusOn("[data-report]");
        });
    });

    $effect(() => {
        if (report === null || index === null || width.px === 0) return;
        void preview.load(serverUrl, {report: report.id, index, width: width.px});
    });
</script>

<div
    bind:this={dialog}
    class="modal-open modal"
    role="dialog"
    aria-modal="true"
    aria-label="Choose a report"
    data-testid="custom-chooser"
    use:dismissible={{trap: true, onDismiss: onClose}}
>
    <form class="modal-box flex max-h-[85dvh] w-11/12 flex-col gap-3 {report === null ? 'max-w-xl' : 'max-w-5xl'}" onsubmit={(event) => void choose(event)}>
        {#if report === null}
            <div>
                <h3 class="text-base font-semibold">Choose a report</h3>
                <p class="text-sm text-muted">Reports made in Ledgeline Reporter, from your books' folder{canBrowse ? " or anywhere else" : ""}.</p>
            </div>
            {#if (list.value?.reports.length ?? 0) >= FIND_FROM}
                <input type="search" class="input w-full input-sm" placeholder="Find a report" aria-label="Find a report" bind:value={find} />
            {/if}
            <div class="min-h-0 flex-1 overflow-y-auto">
                {#if list.view === "error"}
                    <p class="text-sm text-error-text" role="alert">{list.error?.message}</p>
                {:else if list.view === "loading"}
                    <p class="py-6 text-center text-sm text-muted">Looking for reports…</p>
                {:else if list.value?.reports.length === 0}
                    <p class="py-6 text-center text-sm text-muted" data-testid="custom-none-found">
                        No reports in your books' folder yet. Make one in <ReporterLink>Ledgeline Reporter</ReporterLink>{canBrowse
                            ? ", or browse for one kept elsewhere"
                            : ""}.
                    </p>
                {:else}
                    <ul class="menu w-full p-0" data-testid="custom-reports">
                        {#each found as r (r.id)}
                            <li>
                                <button type="button" class="flex flex-col items-start gap-0" data-report={r.id} onclick={() => void open(r)}>
                                    <span class="font-medium">{r.title}</span>
                                    <span class="text-xs wrap-anywhere text-muted">{r.file}</span>
                                </button>
                            </li>
                        {:else}
                            <li class="py-6 text-center text-sm text-muted">No report called that.</li>
                        {/each}
                    </ul>
                {/if}
                {#if list.value?.truncated}
                    <p class="mt-2 text-xs text-muted">There are too many files here to look through them all, so some reports may be missing.</p>
                {/if}
            </div>
        {:else}
            <div>
                <h3 class="text-base font-semibold">Choose what to show from <em>{report.title}</em></h3>
                <p class="text-xs wrap-anywhere text-muted">{report.file}</p>
            </div>
            <div class="grid min-h-0 flex-1 grid-rows-[auto_minmax(0,1fr)] gap-4 md:grid-cols-[14rem_minmax(0,1fr)] md:grid-rows-1">
                <div class="max-h-40 overflow-y-auto md:max-h-none">
                    {#if contents.view === "error"}
                        <p class="text-sm text-error-text" role="alert">{contents.error?.message}</p>
                    {:else if blocks === null}
                        <p class="text-sm text-muted">Reading the report…</p>
                    {:else if blocks.length === 0}
                        <p class="text-sm text-muted" data-testid="custom-no-blocks">This report has no charts or tables in it yet.</p>
                    {:else}
                        <fieldset class="flex flex-col" data-testid="custom-blocks">
                            <legend class="sr-only">Charts and tables</legend>
                            {#each blocks as block (block.index)}
                                <label
                                    class="flex cursor-pointer items-center gap-2 rounded-field px-2 py-1.5 text-sm hover:bg-base-200 has-checked:bg-base-200"
                                >
                                    <input type="radio" name="custom-block" class="radio radio-xs" value={block.index} bind:group={index} />
                                    <span class="min-w-0 wrap-anywhere">{block.title}</span>
                                </label>
                            {/each}
                        </fieldset>
                    {/if}
                </div>
                <div class="min-h-48 overflow-y-auto" data-testid="custom-preview" aria-busy={preview.status === "loading"}>
                    <!-- Measured inside the scrolling box, so its scrollbar is already off the width. -->
                    <div bind:this={pane}>
                        {#if index !== null}
                            {#if preview.status === "error"}
                                <p class="text-sm text-error-text" role="alert">{preview.error?.message}</p>
                            {:else if drawn !== null}
                                <div class="transition-opacity {drawnIsPicked ? '' : 'opacity-40'}">
                                    {#if drawn.problem !== null}
                                        <ReportProblem problem={drawn.problem} />
                                    {:else}
                                        <ReportBlockView block={drawn} />
                                    {/if}
                                </div>
                            {:else}
                                <div class="flex justify-center py-16" aria-label="Drawing it"><span class="loading loading-spinner"></span></div>
                            {/if}
                        {/if}
                    </div>
                </div>
            </div>
        {/if}

        {#if failure !== null}
            <p class="text-sm text-error-text" role="alert" data-testid="custom-choose-failed">{failure}</p>
        {/if}
        <div class="modal-action mt-0 flex-wrap">
            {#if report === null}
                {#if canBrowse}
                    <button type="button" class="btn mr-auto btn-sm" disabled={busy !== null} onclick={() => void browse()} data-testid="custom-browse">
                        {busy === "browse" ? "Choosing…" : "Browse…"}
                    </button>
                {/if}
                <button type="button" class="btn btn-ghost btn-sm" onclick={onClose}>Cancel</button>
            {:else}
                <button type="button" class="btn mr-auto btn-ghost btn-sm" onclick={back} data-testid="custom-back">Other reports</button>
                <button type="button" class="btn btn-ghost btn-sm" onclick={onClose}>Cancel</button>
                <button type="submit" class="btn btn-primary btn-sm" disabled={index === null || busy !== null} data-testid="custom-choose">
                    {busy === "choose" ? "Saving…" : "Show this"}
                </button>
            {/if}
        </div>
    </form>
    <button type="button" class="modal-backdrop" onclick={onClose} aria-label="Close"></button>
</div>
