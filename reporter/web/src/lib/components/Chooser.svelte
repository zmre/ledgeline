<!-- The report chooser (`/`, `mod+k`), on MBR's search with
     the `type:report` facet as a locked chip. Backspace in an empty query
     removes the chip (every note); Tab toggles this folder only; ↑/↓ or
     Ctrl+N/P move; Enter opens (Cmd/Ctrl+Enter too, until a second window
     exists); Esc closes. -->
<script lang="ts">
    import {inView} from "#lib/keys/inView.js";
    import {imeComposing} from "#ui/keys/ime.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {app} from "#lib/app.svelte.js";
    import {mbrSearch} from "#lib/api.js";
    import {
        backspace,
        emptyList,
        folderOf,
        hitRows,
        moveSelection,
        needsSearch,
        REPORT_FACET,
        searchQuery,
        type ChooserRow,
        type ChooserState,
    } from "#lib/chooser.js";
    import {localToday} from "#ui/format/localToday.js";

    registerKeys({id: "chooser", priority: PRIORITY.overlay, modal: true, bindings: []});

    let cs = $state<ChooserState>({chip: true, query: "", folderOnly: false});
    let rows = $state<ChooserRow[]>([]);
    let selected = $state(0);
    let error = $state<string | null>(null);
    let seq = 0;
    /** The rows are still the ones from before the last keystroke: its search hasn't answered. */
    let searching = false;
    /** Enter was pressed while it hadn't: open the first hit when it does. */
    let openFirst = false;

    const folder = $derived(cs.folderOnly ? folderOf(app.path) : undefined);

    $effect(() => {
        const current = {...cs};
        const scope = folder;
        const mine = ++seq;
        error = null;
        searching = needsSearch(current);
        if (!searching) {
            rows = emptyList(app.reports, app.recents, scope);
            selected = 0;
            return;
        }
        const timer = setTimeout(() => {
            mbrSearch({q: searchQuery(current), limit: 30, folder: scope, folder_scope: scope === undefined ? "everywhere" : "current", today: localToday()})
                .then((hits) => {
                    if (mine !== seq) return;
                    rows = hitRows(hits, app.reports);
                    selected = 0;
                    searching = false;
                    if (openFirst) choose(rows[0]);
                })
                .catch((e: unknown) => {
                    if (mine !== seq) return;
                    searching = false;
                    error = e instanceof Error ? e.message : String(e);
                })
                .finally(() => {
                    if (mine === seq) openFirst = false;
                });
        }, 120);
        return () => clearTimeout(timer);
    });

    function change(next: ChooserState): void {
        cs = next;
        openFirst = false;
    }

    function choose(row: ChooserRow | undefined): void {
        if (row === undefined) return;
        if (row.path !== null) app.open(row.path);
        else app.say("That note isn't a report in this folder.");
        app.chooserOpen = false;
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        const ctrl = event.ctrlKey && !event.metaKey && !event.altKey;
        if (event.key === "ArrowDown" || (ctrl && event.key === "n")) {
            event.preventDefault();
            selected = moveSelection(selected, 1, rows.length);
        } else if (event.key === "ArrowUp" || (ctrl && event.key === "p")) {
            event.preventDefault();
            selected = moveSelection(selected, -1, rows.length);
        } else if (event.key === "Enter") {
            event.preventDefault();
            if (searching) openFirst = true;
            else choose(rows[selected]);
        } else if (event.key === "Tab") {
            event.preventDefault();
            change({...cs, folderOnly: !cs.folderOnly});
        } else if (event.key === "Backspace") {
            const next = backspace(cs);
            if (next !== cs) {
                event.preventDefault();
                change(next);
            }
        }
    }
</script>

<div
    class="modal-open modal items-start pt-[10vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Find a report"
    data-testid="chooser"
    use:dismissible={{onDismiss: () => (app.chooserOpen = false), trap: true}}
>
    <div class="modal-box flex max-w-xl flex-col gap-2 p-3">
        <div class="flex items-center gap-2 rounded-field border border-base-300 px-2">
            {#if cs.chip}
                <span class="badge shrink-0 badge-sm badge-primary" data-testid="chooser-chip">{REPORT_FACET}</span>
            {/if}
            <!-- svelte-ignore a11y_autofocus -->
            <input
                class="input w-full border-0 input-ghost px-0 focus:outline-none"
                placeholder={cs.chip ? "Find a report…" : "Search every note…"}
                aria-label="Search"
                autofocus
                value={cs.query}
                oninput={(e) => change({...cs, query: e.currentTarget.value})}
                {onkeydown}
            />
            <span class="shrink-0 text-xs text-base-content/60">{cs.folderOnly ? "this folder" : "everywhere"} · Tab</span>
        </div>
        {#if error !== null}
            <p class="text-sm text-error" role="alert">{error}</p>
        {/if}
        <ul class="menu w-full p-0" role="listbox" aria-label="Reports" data-testid="chooser-results">
            {#each rows as row, i (row.url)}
                <li role="option" aria-selected={i === selected} use:inView={i === selected}>
                    <button type="button" data-control class:menu-active={i === selected} onclick={() => choose(row)}>
                        <span class="flex min-w-0 flex-col items-start">
                            <span class="truncate">{row.title}</span>
                            <span class="truncate text-xs text-base-content/60">{row.detail}</span>
                        </span>
                    </button>
                </li>
            {:else}
                <li class="p-2 text-sm text-base-content/60">Nothing found.</li>
            {/each}
        </ul>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => (app.chooserOpen = false)}></button>
</div>
