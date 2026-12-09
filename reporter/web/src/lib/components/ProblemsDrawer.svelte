<!-- The Problems drawer (plan 58 U14), as in Ledgeline: every area's
     problems (`lib/problems.svelte.ts`), grouped by source, each with its
     fix where there is one and a link to the report it is about. Tab moves,
     Enter runs, Esc closes. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {PROBLEM_SOURCES, problems, type Problem} from "#lib/problems.svelte.js";
    import {shell} from "#lib/shell.svelte.js";

    registerKeys({id: "problems", priority: PRIORITY.overlay, modal: true, bindings: []});

    const LABELS: Record<string, string> = {reports: "This report", trackers: "Trackers", journals: "The folder", accounts: "Accounts"};

    const groups = $derived.by(() => {
        const sources = Object.keys(problems.bySource).filter((s) => problems.bySource[s].length > 0);
        const rank = (s: string): number => {
            const at = (PROBLEM_SOURCES as readonly string[]).indexOf(s);
            return at < 0 ? PROBLEM_SOURCES.length : at;
        };
        return sources.sort((a, b) => rank(a) - rank(b) || a.localeCompare(b)).map((source) => ({source, items: problems.bySource[source]}));
    });

    function close(): void {
        shell.problemsOpen = false;
    }

    async function fix(problem: Problem): Promise<void> {
        if (problem.fix === undefined) return;
        try {
            close();
            await problem.fix.run();
        } catch (error) {
            app.say(error instanceof Error ? error.message : String(error), "error");
        }
    }

    const isReport = (path: string | undefined): path is string => path !== undefined && app.reports.some((r) => r.path === path);
</script>

<div
    class="fixed inset-0 z-40 flex flex-row-reverse"
    role="dialog"
    aria-modal="true"
    aria-label="Problems"
    data-testid="problems-drawer"
    use:dismissible={{onDismiss: close, trap: true, initial: "button[data-fix]"}}
>
    <!-- The panel comes first, so it has the focus; `flex-row-reverse` puts it on the right. -->
    <aside class="flex h-full w-96 max-w-[90vw] min-w-0 flex-col gap-3 overflow-x-hidden overflow-y-auto bg-base-200 p-4 shadow-xl">
        <header class="flex items-center gap-2">
            <h2 class="mr-auto text-base font-semibold">Problems</h2>
            <span class="text-sm text-base-content/60">{problems.count === 1 ? "1 problem" : `${problems.count} problems`}</span>
            <button type="button" class="btn btn-circle btn-ghost btn-xs" data-control aria-label="Close" title="Close (Escape)" onclick={close}>✕</button>
        </header>
        {#each groups as group (group.source)}
            <section aria-label={LABELS[group.source] ?? group.source} data-testid="problems-group" data-source={group.source}>
                <h3 class="mb-1 text-xs font-semibold tracking-wide text-base-content/60 uppercase">{LABELS[group.source] ?? group.source}</h3>
                <ul class="flex flex-col gap-2">
                    {#each group.items as problem (problem.id)}
                        <li class="rounded-box bg-base-100 p-2 text-sm" data-testid="problem" data-severity={problem.severity}>
                            <div class="flex items-start gap-2">
                                <span class="mt-0.5 badge shrink-0 badge-xs {problem.severity === 'error' ? 'badge-error' : 'badge-warning'}">
                                    {problem.severity}
                                </span>
                                <span class="min-w-0 font-medium break-words">{problem.title}</span>
                            </div>
                            {#if problem.detail !== undefined}
                                <p class="mt-1 text-xs break-words whitespace-pre-wrap text-base-content/70">{problem.detail}</p>
                            {/if}
                            {#if problem.fix !== undefined || (isReport(problem.path) && problem.path !== app.path)}
                                <div class="mt-2 flex flex-wrap gap-2">
                                    {#if problem.fix !== undefined}
                                        <button type="button" class="btn btn-xs" data-control data-fix onclick={() => void fix(problem)}>
                                            {problem.fix.label}
                                        </button>
                                    {/if}
                                    {#if isReport(problem.path) && problem.path !== app.path}
                                        <button
                                            type="button"
                                            class="btn btn-ghost btn-xs"
                                            data-control
                                            data-open
                                            title={problem.path}
                                            onclick={() => {
                                                close();
                                                app.open(problem.path ?? null);
                                            }}
                                        >
                                            Open the report
                                        </button>
                                    {/if}
                                </div>
                            {/if}
                        </li>
                    {/each}
                </ul>
            </section>
        {:else}
            <p class="text-sm text-base-content/60" data-testid="problems-empty">No problems.</p>
        {/each}
    </aside>
    <button type="button" class="flex-1 cursor-default bg-black/30" data-control aria-label="Close" onclick={close}></button>
</div>
