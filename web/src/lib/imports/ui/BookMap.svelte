<script lang="ts">
    // Where everything in a whole-book export is going: the records that can't
    // be read, the accounts, the names worth a look, and the rest behind Show.
    //
    // One keyboard cursor runs through all of it, in the order it is shown. It
    // begins at the first thing to answer, and answering moves it to the next
    // one, so the whole page can be done with `y` and a few names typed.
    // Nothing here writes: `qbJournalStore` holds every answer until Import.
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {hint, keyHintsShown} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {onMount, tick} from "svelte";
    import {SvelteSet} from "svelte/reactivity";
    import {
        accountProblem,
        asksToCompare,
        counted,
        findRows,
        KIND_WORDS,
        namesInTree,
        newAccounts,
        openChecks,
        sharedNote,
        withDigitsGrouped,
        type MapRow,
        type MapSection,
        type NameInTree,
    } from "../bookMapping";
    import {problemsTitle, type ProblemRow} from "../bookProblems";
    import type {BookFix, QbListType, QbReconciled, SourceKind} from "../importTypes";
    import {listTypeWords} from "../qbJournalModel";
    import {qbJournalStore} from "../qbJournalStore.svelte";
    import BookProblem from "./BookProblem.svelte";
    import BookRow from "./BookRow.svelte";

    let {
        stageId,
        accountNames,
        app,
        listTypes = {},
        disabled,
        onImport,
    }: {
        stageId: string;
        accountNames: string[];
        /** The app the file came from, in the middle of a sentence. */
        app: string;
        /** What QuickBooks' Account List says each name is. */
        listTypes?: Readonly<Record<string, QbListType>>;
        /** An import is being written. */
        disabled: boolean;
        onImport: () => void;
    } = $props();

    const uid = $props.id();

    const HINTS = [
        ["j k", "move"],
        ["y", "looks right"],
        ["Enter", "change the account"],
        ["t", "say what it is"],
        ["e", "examples"],
        ["?", "every key"],
    ] as const;

    type Item =
        {readonly key: string; readonly problem: ProblemRow} | {readonly key: string; readonly problem: null; readonly row: MapRow; readonly place: NameInTree};
    type Part = "account" | "kind" | "examples" | "fix" | "record";

    let find = $state("");
    let showSure = $state(false);
    /** What is open, and on which row: one thing at a time. */
    let opened = $state<{readonly key: string; readonly part: Part} | null>(null);
    let draft = $state("");
    let rowProblem = $state<{readonly key: string; readonly message: string} | null>(null);
    /** Said to a screen reader after an answer. */
    let said = $state("");
    const selected = new SvelteSet<string>();
    let findField = $state<HTMLInputElement | null>(null);

    const preview = $derived(qbJournalStore.preview);
    const finding = $derived(find.trim() !== "");
    const rows = $derived(preview?.keep === null ? qbJournalStore.rows : []);
    const found = $derived(findRows(rows, find));
    const problems = $derived(qbJournalStore.problems);
    const waiting = $derived(openChecks(rows).length);
    /** The reconciled total of each account the source says one for, beside the first name it goes by. */
    const reconciled = $derived(
        new Map<string, QbReconciled>(
            qbJournalStore.marks.reconciled.flatMap((entry) => (entry.sources[0] === undefined ? [] : [[entry.sources[0], entry] as const]))
        )
    );

    /** What each account comes to beside what the file has for it, by each name it goes by. */
    const sums = $derived(
        new Map(
            (qbJournalStore.isSameChanged ? [] : (qbJournalStore.preview?.arrival?.balances ?? [])).flatMap((sum) =>
                sum.names.map((name) => [name, sum] as const)
            )
        )
    );
    const unplaced = $derived(qbJournalStore.marks.reconciled.filter((entry) => !rows.some((row) => row.source.name === entry.sources[0])));

    function inSection(section: MapSection): Item[] {
        const mine = found.filter((row) => row.section === section);
        const places = namesInTree(mine);
        return mine.map((row, i) => ({key: `name:${row.source.name}`, problem: null, row, place: places[i]}));
    }
    const problemItems = $derived<Item[]>(finding ? [] : problems.map((problem) => ({key: `problem:${problem.problem.id}`, problem})));
    const accountItems = $derived(inSection("accounts"));
    const checkItems = $derived(inSection("check"));
    const sureItems = $derived(inSection("sure"));
    const sureShown = $derived(showSure || finding);
    const items = $derived([...problemItems, ...accountItems, ...checkItems, ...(sureShown ? sureItems : [])]);

    const cursor = listCursor<Item>(
        () => items,
        (item) => item.key
    );
    const current = $derived(cursor.item);
    /** The accounts to complete from: the journal's, and the ones this import adds. */
    const offered = $derived([...accountNames, ...newAccounts(rows, accountNames)]);

    function url(): string | null {
        return settings.serverUrl;
    }

    // --- the cursor -------------------------------------------------------------

    function rowId(key: string): string {
        return `${uid}-${key}`;
    }

    function element(key: string): HTMLElement | null {
        return document.getElementById(rowId(key));
    }

    /** Put the row on screen, and the focus on it unless what it opened has taken that. */
    function show(focus = true): void {
        const key = cursor.key;
        if (typeof key !== "string") return;
        void tick().then(() => {
            const row = element(key);
            if (focus) row?.focus({preventScroll: true});
            // One too tall for the window shows its beginning.
            row?.scrollIntoView?.({block: isTall(row.offsetHeight) ? "start" : "nearest"});
        });
    }

    /** Too tall for the window to show with room around it. */
    function isTall(height: number): boolean {
        return height > window.innerHeight * 0.7;
    }

    function moveTo(at: number): void {
        close();
        cursor.to(at);
        show();
    }

    /** Whether the row can be seen. An answer given to one off screen would be a guess, so the first press only shows it. */
    function onScreen(): boolean {
        const row = current === null ? null : element(current.key);
        if (row === null) return false;
        const box = row.getBoundingClientRect();
        // One too tall to be seen whole is seen when it begins in the upper half.
        const end = isTall(box.height) ? box.top + window.innerHeight / 2 : box.bottom;
        if (box.top >= 0 && end <= window.innerHeight) return true;
        show();
        return false;
    }

    /** An account whose reconciled total hasn't been compared with a statement yet. */
    function asksAboutStatement(row: MapRow): boolean {
        const entry = reconciled.get(row.source.name);
        return entry !== undefined && asksToCompare(entry) && qbJournalStore.matchesStatement(entry.account) === null;
    }

    function isOpen(item: Item): boolean {
        if (item.problem !== null) return item.problem.state === "open";
        return (item.row.section === "check" && !item.row.settled) || asksAboutStatement(item.row);
    }

    /** On to the next thing to answer, or to Import when there is none. */
    function next(): void {
        const from = cursor.index;
        const order = [...items.slice(from + 1), ...items.slice(0, from + 1)];
        const open = order.find(isOpen);
        if (open === undefined) {
            close();
            document.querySelector<HTMLElement>('[data-testid="qb-commit"]')?.focus({preventScroll: true});
            return;
        }
        moveTo(items.indexOf(open));
    }

    onMount(() => {
        const first = items.findIndex(isOpen);
        if (first >= 0) {
            cursor.to(first);
            void tick().then(() => {
                if (cursor.key !== null) element(String(cursor.key))?.focus({preventScroll: true});
            });
        } else if (qbJournalStore.missing.length === 0) {
            // A kept name whose type is a guess comes before Import: `data-look`, in the table above.
            document.querySelector<HTMLElement>('[data-testid="qb-keep"] [data-look], [data-testid="qb-commit"]')?.focus({preventScroll: true});
        }
    });

    // --- what is open -----------------------------------------------------------

    function close(): void {
        opened = null;
        rowProblem = null;
    }

    function partOf<P extends Part>(item: Item, ...parts: P[]): P | null {
        const part = opened?.key === item.key ? opened.part : null;
        return parts.find((candidate) => candidate === part) ?? null;
    }

    function toggle(item: Item, part: Part): void {
        const shut = opened?.key === item.key && opened.part === part;
        close();
        if (!shut) opened = {key: item.key, part};
        cursor.to(items.indexOf(item));
        show(shut || part === "examples" || part === "record");
    }

    function toggleExamples(item: Item): void {
        if (item.problem !== null) {
            toggle(item, "record");
            return;
        }
        toggle(item, "examples");
        const serverUrl = url();
        if (serverUrl === null || opened === null) return;
        void qbJournalStore.loadExamples(serverUrl, stageId, item.row.source.name).then(() => {
            if (partOf(item, "examples") !== null) show(false);
        });
    }

    // --- answers ----------------------------------------------------------------

    /** The names an answer is for: the selected ones, or the cursor's. */
    function targets(item: Item): readonly MapRow[] {
        if (selected.size > 0) return rows.filter((row) => selected.has(row.source.name));
        return item.problem === null ? [item.row] : [];
    }

    function forWhom(names: readonly MapRow[]): string {
        return names.length === 1 ? names[0].source.name : counted(names.length, "name");
    }

    function edit(item: Item): void {
        if (disabled) return;
        if (item.problem !== null) {
            if (item.problem.state === "open") toggle(item, item.problem.problem.fix === null ? "record" : "fix");
            return;
        }
        const names = targets(item);
        const accounts = new Set(names.map((row) => row.account));
        draft = accounts.size === 1 ? (names[0].account ?? "") : "";
        close();
        cursor.to(items.indexOf(item));
        opened = {key: item.key, part: "account"};
        show(false);
        // Typing replaces what is there; an arrow key edits it instead.
        void tick().then(() => {
            const field = element(item.key)?.querySelector<HTMLInputElement>('input:not([type="checkbox"])');
            field?.select();
        });
    }

    /** Whether the typed account is done with by Enter, or by the focus going elsewhere, which only keeps a change. */
    function saveAccount(item: Item): void {
        if (item.problem !== null || partOf(item, "account") === null) return;
        const pressed = document.activeElement?.tagName === "INPUT" && element(item.key)?.contains(document.activeElement) === true;
        const names = targets(item);
        const account = draft.trim();
        const changed = names.some((row) => row.account !== account);
        if (!pressed && (account === "" || !changed)) {
            close();
            return;
        }
        const problem = accountProblem(account);
        if (problem !== null) {
            rowProblem = {key: item.key, message: problem};
            return;
        }
        const wasOpen = names.some((row) => row.section === "check" && !row.settled);
        close();
        const serverUrl = url();
        if (serverUrl === null) return;
        // An answer that changes nothing still settles a name that was asked about.
        if (changed || wasOpen) {
            qbJournalStore.answer(
                serverUrl,
                stageId,
                names.map((row) => row.source.name),
                {account}
            );
            said = `${forWhom(names)} ${names.length === 1 ? "goes" : "go"} to ${account}. ${left()}`;
        }
        selected.clear();
        if (!pressed) return;
        if (wasOpen) next();
        else show();
    }

    function cancelAccount(): void {
        close();
        show();
    }

    function pickKind(item: Item, kind: SourceKind): void {
        const serverUrl = url();
        const names = targets(item);
        close();
        if (serverUrl !== null) {
            qbJournalStore.answer(
                serverUrl,
                stageId,
                names.map((row) => row.source.name),
                {kind}
            );
            said = `${forWhom(names)}: ${KIND_WORDS[kind].label}. ${left()}`;
        }
        selected.clear();
        // Not on to the next: the new kind brings an account, worth seeing first.
        show();
    }

    function accept(item: Item): void {
        if (disabled) return;
        if (item.problem !== null) {
            next();
            return;
        }
        const names = targets(item);
        const serverUrl = url();
        if (serverUrl === null) return;
        if (names.some((row) => row.account === null && !row.pending)) {
            edit(item);
            return;
        }
        if (selected.size === 0 && asksAboutStatement(item.row)) {
            answerStatement(item.row, true);
            return;
        }
        // Each keeps its own account, so they are answered one by one; the store asks the engine once.
        const open = names.filter((row) => row.section === "check" && !row.settled && row.account !== null);
        for (const row of open) qbJournalStore.answer(serverUrl, stageId, [row.source.name], {account: row.account ?? undefined});
        if (open.length > 0) said = `${forWhom(open)} ${open.length === 1 ? "is" : "are"} right as shown. ${left()}`;
        selected.clear();
        next();
    }

    function undo(item: Item): void {
        const serverUrl = url();
        if (serverUrl === null || disabled) return;
        if (item.problem !== null) {
            qbJournalStore.reopenProblem(serverUrl, stageId, item.problem.problem.id);
        } else {
            const names = targets(item).map((row) => row.source.name);
            qbJournalStore.unanswer(serverUrl, stageId, names);
            selected.clear();
        }
        close();
        said = `Undone. ${left()}`;
        show();
    }

    function answerStatement(row: MapRow, matches: boolean): void {
        const entry = reconciled.get(row.source.name);
        if (entry === undefined) return;
        qbJournalStore.setMatchesStatement(entry.account, matches);
        said = matches ? `${row.source.name} matches your statement.` : `${row.source.name} doesn't match your statement.`;
        // One that doesn't match has something to read.
        if (matches) next();
        else show();
    }

    function select(item: Item): void {
        if (item.problem !== null) return;
        const {name} = item.row.source;
        if (selected.has(name)) selected.delete(name);
        else selected.add(name);
        said = `${counted(selected.size, "name")} selected.`;
    }

    // --- records that can't be read -----------------------------------------------

    function saveFix(fix: BookFix): void {
        const serverUrl = url();
        if (serverUrl === null) return;
        close();
        qbJournalStore.fix(serverUrl, stageId, fix);
        next();
    }

    function skip(item: Item): void {
        if (item.problem === null || disabled) return;
        if (item.problem.state !== "open") {
            undo(item);
            return;
        }
        qbJournalStore.skipProblems([item.problem.problem.id]);
        said = "Left out.";
        next();
    }

    function skipAll(): void {
        qbJournalStore.skipProblems(problems.filter((row) => row.state === "open").map((row) => row.problem.id));
        said = "All left out.";
        next();
    }

    function more(): void {
        const serverUrl = url();
        if (serverUrl !== null) void qbJournalStore.moreProblems(serverUrl, stageId);
    }

    /** How many are left, said after an answer. */
    function left(): string {
        const open = openChecks(qbJournalStore.rows).length;
        return open === 0 ? "Nothing left to check." : `${counted(open, "name")} left to check.`;
    }

    // --- keys ---------------------------------------------------------------------

    function on(run: (item: Item) => void): () => void {
        return () => {
            if (current !== null && onScreen()) run(current);
        };
    }

    function escape(): void {
        if (opened !== null) {
            close();
            show();
        } else if (selected.size > 0) selected.clear();
        else find = "";
    }

    function leaveFind(event: KeyboardEvent): void {
        if (event.key === "Escape") find = "";
        else if (event.key !== "Enter" && event.key !== "ArrowDown") return;
        event.preventDefault();
        findField?.blur();
        if (items.length > 0) moveTo(event.key === "Escape" && cursor.index >= 0 ? cursor.index : 0);
    }

    const move = (delta: number) => (): void => moveTo(cursor.index < 0 ? (delta > 0 ? 0 : items.length - 1) : cursor.index + delta);
    const some = (): boolean => items.length > 0;
    const onName = (): boolean => current !== null && current.problem === null && !disabled;

    registerKeys({
        id: "book-map",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next name", group: "Imports", enabled: some, run: move(1)},
            {keys: "ArrowDown", label: "Next name", group: "Imports", enabled: some, run: move(1)},
            {keys: "k", label: "Previous name", group: "Imports", enabled: some, run: move(-1)},
            {keys: "ArrowUp", label: "Previous name", group: "Imports", enabled: some, run: move(-1)},
            {keys: "g g", label: "First name", group: "Imports", enabled: some, run: () => moveTo(0)},
            {keys: "G", label: "Last name", group: "Imports", enabled: some, run: () => moveTo(items.length - 1)},
            {keys: "y", label: "Looks right, on to the next", group: "Imports", enabled: () => current !== null && !disabled, run: on(accept)},
            {
                keys: "Enter",
                label: "Change the account, or correct the record",
                group: "Imports",
                enabled: () => current !== null && !disabled,
                run: () => {
                    if (!activateFocused()) on(edit)();
                },
            },
            {keys: "t", label: "Say what it is", group: "Imports", enabled: onName, run: on((item) => toggle(item, "kind"))},
            {keys: "e", label: "Show examples", group: "Imports", enabled: () => current !== null, run: on(toggleExamples)},
            {keys: "x", label: "Select several", group: "Imports", enabled: onName, run: on(select)},
            {keys: "z", label: "Undo an answer", group: "Imports", enabled: () => current !== null && !disabled, run: on(undo)},
            {
                keys: "n",
                label: "It doesn't match my statement",
                group: "Imports",
                enabled: () => current !== null && current.problem === null && asksAboutStatement(current.row),
                run: on((item) => item.problem === null && answerStatement(item.row, false)),
            },
            {keys: "s", label: "Leave a record out", group: "Imports", enabled: () => current !== null && current.problem !== null && !disabled, run: on(skip)},
            {
                keys: "S",
                label: "Leave every such record out",
                group: "Imports",
                enabled: () => !disabled && problems.some((row) => row.state === "open"),
                run: skipAll,
            },
            {keys: "v", label: "Show or hide the names we are sure of", group: "Imports", enabled: () => rows.length > 0, run: () => (showSure = !showSure)},
            {keys: "/", label: "Find a name", group: "Imports", enabled: () => rows.length > 0, run: () => findField?.focus()},
            {
                keys: "Escape",
                label: "Close, or clear",
                group: "Imports",
                enabled: () => opened !== null || selected.size > 0 || finding,
                run: escape,
            },
            {keys: "mod+Enter", label: "Import", group: "Imports", once: true, enabled: () => !disabled, run: () => pressImport()},
        ],
    });

    /** Import, or the first name that keeps it from being possible. */
    function pressImport(): void {
        const missing = qbJournalStore.missing[0];
        if (missing === undefined) {
            onImport();
            return;
        }
        find = "";
        if (missing.section === "sure") showSure = true;
        const at = items.findIndex((item) => item.problem === null && item.row.source.name === missing.source.name);
        if (at >= 0) moveTo(at);
    }
</script>

{#snippet heading(title: string, count: number | null, note: string | null)}
    <h3 class="flex flex-wrap items-baseline gap-x-2 px-2 text-sm font-semibold tracking-tight @3xl:px-3">
        {title}
        {#if count !== null}<span class="font-normal text-muted tabular-nums">{count}</span>{/if}
        {#if note !== null}<span class="text-xs font-normal text-muted">{note}</span>{/if}
    </h3>
{/snippet}

{#snippet list(shown: readonly Item[], label: string)}
    <ul class="flex flex-col divide-y divide-base-content/10" aria-label={label}>
        {#each shown as item (item.key)}
            {#if item.problem !== null}
                <BookProblem
                    row={item.problem}
                    id={rowId(item.key)}
                    active={cursor.key === item.key}
                    open={partOf(item, "fix", "record")}
                    {app}
                    {disabled}
                    onActivate={() => cursor.to(items.indexOf(item))}
                    onFix={() => edit(item)}
                    onSave={saveFix}
                    onSkip={() => skip(item)}
                    onUndo={() => undo(item)}
                    onRecord={() => toggle(item, "record")}
                    onClose={() => {
                        close();
                        show();
                    }}
                />
            {:else}
                {@const name = item.row.source.name}
                {@const entry = reconciled.get(name) ?? null}
                <BookRow
                    row={item.row}
                    place={item.place}
                    id={rowId(item.key)}
                    active={cursor.key === item.key}
                    selected={selected.has(name)}
                    open={partOf(item, "account", "kind", "examples")}
                    bind:draft
                    problem={rowProblem?.key === item.key ? rowProblem.message : null}
                    accountNames={offered}
                    examples={qbJournalStore.examplesFor(name)}
                    answered={qbJournalStore.answers[name] !== undefined}
                    reconciled={entry}
                    sum={sums.get(name) ?? null}
                    {app}
                    matches={entry === null ? null : qbJournalStore.matchesStatement(entry.account)}
                    listType={listTypes[name] === undefined ? null : listTypeWords(listTypes[name])}
                    {disabled}
                    onActivate={() => cursor.to(items.indexOf(item))}
                    onSelect={() => select(item)}
                    onEdit={() => edit(item)}
                    onDraftDone={() => saveAccount(item)}
                    onDraftCancel={cancelAccount}
                    onKind={() => toggle(item, "kind")}
                    onPick={(kind) => pickKind(item, kind)}
                    onAccept={() => accept(item)}
                    onUndo={() => undo(item)}
                    onExamples={() => toggleExamples(item)}
                    onMatches={(matches) => answerStatement(item.row, matches)}
                    onClose={() => {
                        close();
                        show();
                    }}
                />
            {/if}
        {/each}
    </ul>
{/snippet}

<div class="@container flex flex-col gap-5" data-testid="book-map">
    <!-- An account the names don't show: QuickBooks' own names are kept, or the engine names one by its account. -->
    {#each unplaced as entry (entry.account)}<p class="text-sm" data-testid="qb-reconciled">{withDigitsGrouped(entry.message)}</p>{/each}
    <p class="sr-only" role="status" aria-live="polite">{said}</p>

    {#if problemItems.length > 0}
        <section class="flex flex-col gap-1 rounded-box border border-warning/50 py-2" aria-label="Records that can't be read" data-testid="qb-problems">
            <div class="flex flex-wrap items-center justify-between gap-2 pr-3">
                {@render heading(problemsTitle(problems, qbJournalStore.unlistedProblems), null, null)}
                {#if problems.filter((row) => row.state === "open").length > 1}
                    <button type="button" class="btn btn-ghost btn-xs" {disabled} title={hint("Leave them all out", "S")} onclick={skipAll}>
                        Leave them all out
                    </button>
                {/if}
            </div>
            <p class="px-2 text-sm text-muted @3xl:px-3">
                Everything else comes in. Correct one here, or in the file and read it again; what you leave out stays out.
            </p>
            {@render list(problemItems, "Records that can't be read")}
            {#if qbJournalStore.unlistedProblems > 0}
                <button type="button" class="btn self-start btn-ghost btn-sm" onclick={more} data-testid="book-more-problems">
                    Show more, {qbJournalStore.unlistedProblems} left
                </button>
            {/if}
        </section>
    {/if}

    {#if rows.length > 0}
        <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <div>
                <h2 class="text-base font-semibold tracking-tight">Where everything goes</h2>
                {#if keyHintsShown()}
                    <p class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted" data-testid="book-keys">
                        {#each HINTS as [keys, what] (keys)}<span><kbd class="kbd kbd-xs">{keys}</kbd> {what}</span>{/each}
                    </p>
                {/if}
            </div>
            <label class="input w-full max-w-xs grow input-sm @lg:w-64 @lg:grow-0">
                <input
                    bind:this={findField}
                    bind:value={find}
                    type="text"
                    placeholder="Find a name"
                    aria-label="Find a name"
                    autocomplete="off"
                    spellcheck="false"
                    onkeydown={leaveFind}
                    data-testid="book-find"
                />
                {#if keyHintsShown()}<kbd class="kbd kbd-xs">/</kbd>{/if}
            </label>
        </div>

        {#if sharedNote(rows) !== null}
            <p class="text-sm" data-testid="book-shared-note">{sharedNote(rows)}</p>
        {/if}

        {#if selected.size > 0}
            <div class="flex flex-wrap items-center gap-2 rounded-box bg-primary/10 px-3 py-2 text-sm" data-testid="book-selection">
                <span class="grow">{counted(selected.size, "name")} selected. What you say next is for all of them.</span>
                <button type="button" class="btn btn-xs" onclick={() => current !== null && edit(current)}>{hint("Same account", "Enter")}</button>
                <button type="button" class="btn btn-xs" onclick={() => current !== null && toggle(current, "kind")}>{hint("What they are", "t")}</button>
                <button type="button" class="btn btn-xs" onclick={() => current !== null && accept(current)}>{hint("Look right", "y")}</button>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => selected.clear()}>{hint("Clear", "Esc")}</button>
            </div>
        {/if}

        {#if found.length === 0}
            <p class="text-sm text-muted" data-testid="book-find-none">No name, account or kind has "{find.trim()}" in it.</p>
        {/if}

        {#if accountItems.length > 0}
            <section class="flex flex-col gap-1" aria-label="Your accounts" data-testid="book-accounts">
                {@render heading("Your accounts", accountItems.length, null)}
                {@render list(accountItems, "Your accounts")}
            </section>
        {/if}
        {#if checkItems.length > 0}
            <section class="flex flex-col gap-1" aria-label="Please check" data-testid="qb-unmapped">
                {@render heading("Please check", checkItems.length, waiting === 0 ? "All answered." : waiting === checkItems.length ? null : `${waiting} left`)}
                {@render list(checkItems, "Please check")}
            </section>
        {/if}
        {#if sureItems.length > 0}
            <section class="flex flex-col gap-1" aria-label="Categories we are sure of" data-testid="book-sure">
                <div class="flex flex-wrap items-center justify-between gap-2">
                    {@render heading("Categories we are sure of", sureItems.length, null)}
                    {#if !finding}
                        <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            aria-expanded={showSure}
                            title={hint(showSure ? "Hide" : "Show", "v")}
                            onclick={() => (showSure = !showSure)}
                            data-testid="book-show-sure"
                        >
                            {showSure ? "Hide" : "Show"}
                        </button>
                    {/if}
                </div>
                {#if sureShown}
                    {@render list(sureItems, "Categories we are sure of")}
                {:else}
                    <p class="px-2 text-sm text-muted @3xl:px-3">Each keeps its name, under spending or income. Show them to change any.</p>
                {/if}
            </section>
        {/if}
    {/if}
</div>
