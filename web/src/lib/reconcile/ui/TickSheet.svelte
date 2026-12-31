<script lang="ts">
    // Step three: tick what is on the statement. The sums stay in sight above
    // the list, and every tick moves them at once. Nothing here is written to
    // the books until Finish.
    //
    // The cursor is a row, and its checkbox has the focus, so a screen reader
    // follows it. With the find field in use the list is what was found.
    import {tick, untrack} from "svelte";
    import {decToInput, markFor, parseAmountInput} from "#lib/api/editMapping.js";
    import {dec, isZero, type Dec} from "#lib/domain/money.js";
    import {shortDay} from "#lib/format/dates.js";
    import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {activateFocused} from "#ui/keys/activateFocused.js";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {listCursor} from "#ui/ui/listCursor.svelte.js";
    import {ignoreRepeats} from "../keys";
    import {sheet} from "../sheet.svelte";
    import {
        balancesOf,
        find,
        foundSection,
        SHOW_STEP,
        sectionsOf,
        sumTicked,
        tickable,
        WAITING_SHOWN,
        type Section,
        type SectionKey,
        type Shown,
    } from "../tally";
    import type {Explained, Explanation, Session, SessionRow} from "../types";
    import {accountName, asPrinted, asSentence, longDay, moneyOf, plural, size} from "../words";
    import AdjustForm from "./AdjustForm.svelte";
    import HelpPanel from "./HelpPanel.svelte";
    import TickRow from "./TickRow.svelte";

    let {
        session,
        canFinish,
        onLeave,
        onChanged,
    }: {
        session: Session;
        /** False on a read-only journal: everything can be checked and nothing written. */
        canFinish: boolean;
        onLeave: () => void;
        /** See what changed in the periods already reconciled. */
        onChanged: () => void;
    } = $props();

    const today = localToday();
    const ZERO = dec(0n, 0);
    const EVERYTHING: Shown = {waiting: Infinity, older: Infinity, early: Infinity, after: Infinity};
    const money = $derived(moneyOf(session.commodity, journal.reportStyles));
    const mark = $derived(markFor(session.commodity));
    const printed = (quantity: Dec): string => money(asPrinted(quantity, session.owed));

    // --- What is shown -------------------------------------------------------

    let shown = $state.raw<Shown>({});
    /** Entries brought out by themselves from among the folded ones. */
    let revealed = $state.raw<ReadonlySet<string>>(new Set());
    let query = $state("");
    /** How many of the found entries are drawn. */
    let foundShown = $state(SHOW_STEP);
    let finder = $state<HTMLInputElement | null>(null);
    let list = $state<HTMLElement | null>(null);
    let barHeight = $state(0);
    /** What the bar lets scroll away: nothing on a wide page, where it is all one row. */
    let factsHeight = $state(0);
    let toolsHeight = $state(0);
    /** One line for a screen reader and for the eye: what a key press couldn't do. */
    let said = $state<string | null>(null);
    let sure = $state(false);
    /** Writing the difference off, in place of the help. */
    let adjusting = $state(false);
    let finishButton = $state<HTMLButtonElement | null>(null);

    const searching = $derived(query.trim() !== "");
    const found = $derived(searching ? find(session.rows, query, parseAmountInput(query.replace(session.commodity, "").trim(), mark)) : []);
    const sections = $derived<Section[]>(searching ? [foundSection(found, foundShown, revealed)] : sectionsOf(session, shown, revealed));
    const drawn = $derived(sections.flatMap((section) => section.rows));
    const places = $derived(new Map(drawn.map((row, position) => [row.id, position])));
    const cursor = listCursor(
        () => drawn,
        (row) => row.id
    );
    /** Where the cursor is drawn: on the first row until it has been moved. */
    const at = $derived(Math.max(0, cursor.index));
    const running = $derived(
        balancesOf(
            session.opening,
            sectionsOf(session, EVERYTHING).flatMap((section) => section.rows),
            sheet.ticked
        )
    );

    const difference = $derived(sheet.difference);
    const off = $derived(difference !== null && !isZero(difference));
    const count = $derived(session.rows.reduce((n, row) => n + (sheet.ticked.has(row.id) ? 1 : 0), 0));
    /** Entries that stay open after this statement: a check in the post. Old ones nobody reconciled are not news. */
    const left = $derived(session.rows.filter((row) => (row.group === "current" || row.group === "waiting") && !sheet.ticked.has(row.id)).length);
    const fromBank = $derived(session.rows.filter((row) => row.fromBank && tickable(row) && row.group !== "older" && !sheet.ticked.has(row.id)));
    /** The entries that come to the statement by themselves; not offered once they are what is ticked. */
    const exact = $derived(off && sheet.exact !== null ? sheet.exact : null);
    const drawnTickable = $derived(drawn.filter(tickable));
    const allTicked = $derived(drawnTickable.length > 0 && drawnTickable.every((row) => sheet.ticked.has(row.id)));

    const EXACT: Record<NonNullable<Explained["exact"]>["which"], string> = {
        cleared: "The entries you had already marked cleared",
        fromBank: "The entries that came from your bank",
        clearedOrFromBank: "The entries that came from your bank or were marked cleared",
        all: "All of these entries",
    };

    // --- Moving --------------------------------------------------------------

    function focusRow(): void {
        void tick().then(() => {
            const row = list?.querySelectorAll<HTMLElement>("[data-row]")[at];
            row?.querySelector<HTMLInputElement>("input")?.focus({preventScroll: true});
            row?.scrollIntoView({block: "nearest"});
        });
    }

    function move(delta: number): void {
        said = null;
        if (cursor.index === -1) cursor.to(delta > 0 ? 1 : 0);
        else cursor.move(delta);
        focusRow();
    }

    /** A new search starts short again. */
    function searched(): void {
        foundShown = SHOW_STEP;
    }

    function show(key: SectionKey): void {
        if (searching) {
            foundShown += SHOW_STEP;
            return;
        }
        const base = key === "waiting" ? (shown.waiting ?? WAITING_SHOWN) : (shown[key] ?? 0);
        shown = {...shown, [key]: base + SHOW_STEP};
    }

    const folds = $derived(sections.filter((section) => section.folded.length > 0));

    /** Bring every fold out, or put them all back. */
    function toggleFolds(): void {
        if (folds.length === 0) {
            shown = {};
            revealed = new Set();
            foundShown = SHOW_STEP;
        } else for (const section of folds) show(section.key);
    }

    /** Put the cursor on an entry of this list, wherever it is folded; false when it isn't on it. */
    function reveal(index: number): boolean {
        const row = session.rows.find((candidate) => candidate.index === index);
        if (row === undefined) return false;
        query = "";
        revealed = new Set([...revealed, row.id]);
        void tick().then(() => {
            cursor.to(drawn.findIndex((candidate) => candidate.id === row.id));
            focusRow();
        });
        return true;
    }

    // --- Ticking -------------------------------------------------------------

    function toggle(row: SessionRow): void {
        said = null;
        if (tickable(row)) sheet.toggle(row.id);
        else
            said = `That one is dated after ${longDay(session.date, today)}. If it is on the statement, ${canEdit(row) ? "change its date first (d)." : "its date has to be changed where it comes from."}`;
    }

    function toggleAt(position: number): void {
        const row = drawn[position];
        if (row === undefined) return;
        cursor.to(position);
        toggle(row);
    }

    /** Tick the row and go on to the next. */
    function tickOn(): void {
        const row = drawn[at];
        if (row === undefined) return;
        cursor.to(at);
        toggle(row);
        if (tickable(row)) cursor.move(1);
        focusRow();
    }

    /** Everything from the last ticked row above down to here. */
    function tickToHere(): void {
        const from = drawn.slice(0, at).findLastIndex((row) => sheet.ticked.has(row.id));
        sheet.set(
            drawn
                .slice(from + 1, at + 1)
                .filter(tickable)
                .map((row) => row.id),
            true
        );
        cursor.to(at + 1);
        focusRow();
    }

    const tickAll = (): void =>
        sheet.set(
            drawnTickable.map((row) => row.id),
            !allTicked
        );

    function findKey(event: KeyboardEvent): void {
        if (event.isComposing) return;
        if (event.key === "Escape") {
            event.preventDefault();
            // The page's own Escape leaves it; this one only leaves the field.
            event.stopPropagation();
            if (searching) query = "";
            else focusRow();
        } else if (event.key === "ArrowDown") {
            event.preventDefault();
            cursor.to(0);
            focusRow();
        } else if (event.key === "Enter" && !event.metaKey && !event.ctrlKey && searching) {
            event.preventDefault();
            const open = found.filter((row) => tickable(row) && !sheet.ticked.has(row.id));
            if (open.length === 1) {
                const [row] = open;
                sheet.set([row.id], true);
                query = "";
                said = `Ticked ${row.description || "the entry"}, ${printed(row.quantity)}.`;
            } else if (found.length === 0) said = "No entry here is like that. Press n outside this field to add it.";
            else if (open.length === 0) said = "Already ticked.";
            else {
                said = `${plural(open.length, "entry", "entries")} fit. Pick the one on the statement.`;
                // It may be past the ones drawn.
                if (!places.has(open[0].id)) revealed = new Set([...revealed, open[0].id]);
                cursor.to(places.get(open[0].id) ?? 0);
                focusRow();
            }
        }
    }

    // --- Putting entries right -----------------------------------------------

    const canEdit = (row: SessionRow): boolean => canFinish && editing.canEdit && row.locked === null;

    const LOCKED: Record<NonNullable<SessionRow["locked"]>, string> = {
        csv: "That entry is read straight from a CSV file, so change it there.",
        outsideFolder: "That entry's file is outside your books folder, so it can't be changed here.",
        readOnly: "That entry's file is read-only, so it can't be changed here.",
    };

    function openRow(row: SessionRow | undefined): void {
        if (row === undefined) return;
        said = null;
        if (row.locked !== null) said = LOCKED[row.locked];
        else if (!canEdit(row)) said = "These books are read-only here.";
        else {
            sheet.expect({edited: row.index});
            txnModal.openEdit(row.index);
        }
    }

    /** Add an entry that is on the statement and not in the books; `quantity` when it is known. */
    function addMissing(quantity: Dec | null = null): void {
        sheet.expect({tickNew: true});
        txnModal.openAdd({
            date: session.date,
            account: session.account,
            commodity: session.commodity,
            amount: quantity === null ? "" : decToInput(quantity, mark),
        });
    }

    async function redate(row: SessionRow | undefined): Promise<void> {
        if (row === undefined || row.group !== "after" || row.fingerprint === null || !canEdit(row) || editing.busy) return;
        sheet.expect({tickNew: true});
        const result = await editing.batch([{index: row.index, fingerprint: row.fingerprint, ops: [{op: "setDate", date: session.date}]}]);
        if (result.ok) return;
        sheet.expect(null);
        editing.reportFailure(result.failure);
    }

    // An editor closed without saving: whatever comes next isn't from it.
    $effect(() => {
        if (!txnModal.open && !untrack(() => editing.busy)) sheet.expect(null);
    });

    async function removeEntry(entry: {index: number; fingerprint: string | null}): Promise<void> {
        // The first press is still at it.
        if (editing.busy) return;
        const mine = session.rows.filter((row) => row.index === entry.index && sheet.ticked.has(row.id)).map((row) => row.id);
        // Not lost: deleted on purpose.
        sheet.set(mine, false);
        sheet.expect(null);
        const result = await editing.remove(entry);
        if (result.ok) return;
        sheet.set(mine, true);
        editing.reportFailure(result.failure);
    }

    /** The session a difference was written off in: once it has been read again, all that is left is Finish. */
    let wroteOff: Session | null = null;

    async function writeOff(against: string): Promise<string | null> {
        wroteOff = session;
        const refused = await sheet.adjust(against);
        if (refused === null) {
            sheet.closeHelp();
            adjusting = false;
        } else wroteOff = null;
        return refused;
    }

    $effect(() => {
        const now = session;
        if (wroteOff === null || now === wroteOff) return;
        wroteOff = null;
        if (sheet.matches) finishButton?.focus({preventScroll: true});
    });

    // Matched some other way: the form is not to come back with the next untick.
    $effect(() => {
        if (!off) adjusting = false;
    });

    function openAdjust(): void {
        said = null;
        adjusting = true;
    }

    function closeAdjust(): void {
        adjusting = false;
        focusRow();
    }

    function apply({fix, entries}: Explanation): void {
        said = null;
        switch (fix.type) {
            case "tick":
            case "untick":
                sheet.set(fix.ids, fix.type === "tick");
                break;
            case "show": {
                const entry = entries[0];
                // One in another account, or on an earlier statement, isn't in this list: open it itself.
                if (entry !== undefined && !reveal(entry.index)) {
                    sheet.expect({tickNew: true});
                    txnModal.openEdit(entry.index);
                }
                break;
            }
            case "delete":
                void removeEntry(fix);
                break;
            case "statement":
                void sheet.begin(session.date, fix.statement);
                break;
            case "date":
                if (sheet.statement !== null) void sheet.begin(fix.date, sheet.statement);
                break;
            case "add":
                addMissing(fix.quantity);
                break;
            case "changed":
                onChanged();
        }
    }

    function finish(): void {
        if (!canFinish) said = "These books are read-only here, so there is nothing to finish. Your ticks show whether they agree.";
        else if (sheet.matches) void sheet.finish();
        else sheet.openHelp();
    }

    function toggleHelp(): void {
        if (sheet.helpOpen && !adjusting) sheet.closeHelp();
        else sheet.openHelp();
        adjusting = false;
    }

    function escape(): void {
        if (adjusting) closeAdjust();
        else if (sheet.helpOpen) sheet.closeHelp();
        else if (searching) query = "";
        else onLeave();
    }

    const canAdjust = $derived(canFinish && editing.canEdit);
    /** What it could be, less what can't be done here: a read-only journal's entries can still be looked at. */
    const ideas = $derived((sheet.explained?.explanations ?? []).filter(({fix}) => canAdjust || (fix.type !== "delete" && fix.type !== "add")));
    /** The one shown with that number. */
    const ideaAt = (position: number) => (sheet.helpOpen && off && !adjusting ? ideas[position] : undefined);

    registerKeys({
        id: "reconcile-sheet",
        priority: PRIORITY.widget,
        bindings: [
            {keys: "j", label: "Next entry", group: "Reconcile", run: () => move(1)},
            {keys: "k", label: "Previous entry", group: "Reconcile", run: () => move(-1)},
            {keys: "ArrowDown", label: "Next entry", group: "Reconcile", help: false, run: () => move(1)},
            {keys: "ArrowUp", label: "Previous entry", group: "Reconcile", help: false, run: () => move(-1)},
            {
                keys: " ",
                label: "Tick it and go to the next",
                group: "Reconcile",
                run: () => {
                    if (!activateFocused("[data-row] input")) tickOn();
                },
            },
            {keys: "shift+Space", label: "Tick everything down to here", group: "Reconcile", run: tickToHere},
            {keys: "A", label: "Tick all the entries shown, or none", group: "Reconcile", run: tickAll},
            {keys: "/", label: "Find an entry by payee or amount", group: "Reconcile", run: () => finder?.focus()},
            {
                keys: "Enter",
                label: "Open the entry",
                group: "Reconcile",
                run: () => {
                    if (!activateFocused("[data-row] input")) openRow(drawn[at]);
                },
            },
            {keys: "n", label: "Add an entry that is missing", group: "Reconcile", enabled: () => canFinish && editing.canEdit, run: () => addMissing()},
            {
                keys: "d",
                label: "Date an entry onto this statement",
                group: "Reconcile",
                enabled: () => canFinish && editing.canEdit && drawn[at]?.group === "after",
                once: true,
                run: () => void redate(drawn[at]),
            },
            {keys: "f", label: "Find what is off", group: "Reconcile", enabled: () => off, run: toggleHelp},
            {
                keys: "a",
                label: "Add an adjustment for the difference",
                group: "Reconcile",
                enabled: () => off && canAdjust,
                once: true,
                run: () => (adjusting ? closeAdjust() : openAdjust()),
            },
            {keys: "o", label: "Show or fold older entries", group: "Reconcile", run: toggleFolds},
            {keys: "b", label: "Change the statement's date or balance", group: "Reconcile", run: () => sheet.restate()},
            {
                keys: "y",
                label: "Tick the entries offered",
                group: "Reconcile",
                enabled: () => exact !== null,
                run: () => {
                    if (exact !== null) sheet.replace(exact.ids);
                },
            },
            ...[0, 1, 2, 3, 4].map((position) => ({
                keys: String(position + 1),
                label: "Take the suggestion with that number",
                group: "Reconcile" as const,
                help: position === 0,
                enabled: () => ideaAt(position) !== undefined,
                once: true,
                run: () => {
                    const idea = ideaAt(position);
                    if (idea !== undefined) apply(idea);
                },
            })),
            {keys: "mod+Enter", label: "Finish", group: "Reconcile", fields: true, once: true, run: finish},
            {keys: "Escape", label: "Save for later and leave", group: "Reconcile", run: escape},
        ],
    });

    // The page opens ready to tick.
    $effect(() => untrack(focusRow));

    const HEADS = $derived<Record<SectionKey, string>>({
        waiting: "Still waiting from before",
        older: "Never reconciled",
        early: "Earlier",
        current: session.previous === null ? `Through ${longDay(session.date, today)}` : "Since the last statement",
        after: "Dated just after",
    });

    function foldText({key, rows, folded}: Section): string {
        const more = rows.length > 0 ? "more " : "";
        const ticks = folded.filter((row) => sheet.ticked.has(row.id)).length;
        const done = ticks === 0 ? "" : ` · ${ticks.toLocaleString("en-US")} ticked`;
        const n = folded.length;
        if (searching) return `${n.toLocaleString("en-US")} more found${done}`;
        switch (key) {
            case "older":
                return `${plural(n, `${more}older entry was`, `${more}older entries were`)} never reconciled${done}`;
            case "waiting":
                return `${plural(n, "older one is", "older ones are")} waiting too${done}`;
            case "early":
                return `${plural(n, `${more}entry`, `${more}entries`)} from earlier${done}`;
            case "after":
            case "current":
                return `${plural(n, `${more}entry`, `${more}entries`)} dated after ${shortDay(session.date, today)}`;
        }
    }

    const short = (row: SessionRow): string =>
        row.others.length > 1 ? `${accountName(row.others[0])} and ${row.others.length - 1} more` : row.others.map(accountName).join("");
</script>

{#snippet sum(label: string, value: string)}
    <div class="flex flex-col">
        <span class="text-xs text-muted">{label}</span>
        <span class="font-mono text-sm tabular-nums sm:text-base">{value}</span>
    </div>
{/snippet}

{#snippet adjustButton()}
    {#if canAdjust}
        <button type="button" class="btn btn-ghost btn-xs" onclick={openAdjust} data-testid="reconcile-adjust-open">
            Add an adjustment… <kbd class="kbd kbd-xs">a</kbd>
        </button>
    {/if}
{/snippet}

<!-- The bar sticks under the header as measured, or the iOS app's native bar. On a phone what it started at and what the
     statement says scroll away above it (its `top` is that much higher), and the row with the buttons doesn't stick: the
     difference and Finish are what must stay in sight. The page's scroll padding covers the header, so a row's scroll
     margin adds only what sticks below it. -->
<div
    class="flex flex-col gap-3 [--reconcile-tools:0px] sm:[--reconcile-tools:var(--reconcile-tools-height)]"
    style:--reconcile-tools-height="{toolsHeight}px"
    style:--reconcile-bar-top="calc(max(var(--ll-header-height, 0px), var(--ll-chrome-top)) - {factsHeight}px)"
    style:--reconcile-top="calc({barHeight - factsHeight}px + var(--reconcile-tools) + 0.5rem)"
>
    <!-- Its backdrop reaches up over <main>'s padding, so no row shows between it and the header. -->
    <div class="sticky top-(--reconcile-bar-top) z-20 -mt-2 -mb-3 bg-base-100 pt-2" bind:clientHeight={barHeight} data-testid="reconcile-bar">
        <div class={["overflow-hidden rounded-box border bg-base-200", sheet.matches ? "border-success" : "border-base-300"]}>
            <div
                class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 px-4 sm:flex sm:flex-wrap sm:gap-x-8 sm:gap-y-2 sm:py-3"
                data-testid="reconcile-sums"
            >
                <div class="col-span-2 grid grid-cols-3 items-end gap-x-3 pt-3 sm:contents" bind:clientHeight={factsHeight}>
                    {@render sum("Started at", printed(session.opening))}
                    {@render sum(`Ticked (${count.toLocaleString("en-US")})`, printed(sumTicked(ZERO, session.rows, sheet.ticked)))}
                    <div class="flex flex-col">
                        <span class="text-xs text-muted">{session.owed ? "Statement: owed" : "Statement"}</span>
                        <button
                            type="button"
                            class="cursor-pointer self-start font-mono text-sm tabular-nums underline decoration-base-content/30 underline-offset-4 hover:decoration-base-content sm:text-base"
                            title={hint("Change the date or balance", "b")}
                            onclick={() => sheet.restate()}
                            data-testid="reconcile-restate"
                        >
                            {sheet.statement === null ? "" : money(sheet.statement)}
                        </button>
                    </div>
                </div>
                <div class="flex flex-col py-2 sm:py-0" aria-live="polite" aria-atomic="true">
                    <span class="text-xs text-muted">Difference</span>
                    <span class="flex items-center gap-1.5 font-mono text-xl font-semibold tabular-nums" data-testid="reconcile-difference">
                        {difference === null ? "" : printed(difference)}
                        {#if sheet.matches}
                            <svg
                                viewBox="0 0 24 24"
                                class="size-5 text-success"
                                fill="none"
                                stroke="currentColor"
                                stroke-width="3"
                                role="img"
                                aria-label="It matches"
                            >
                                <path d="m5 13 4 4L19 7" stroke-linecap="round" stroke-linejoin="round" />
                            </svg>
                        {/if}
                    </span>
                </div>
                <div class="flex items-center justify-end gap-1 sm:ml-auto sm:gap-2">
                    <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        onclick={onLeave}
                        title={hint("Your ticks are kept", "Esc")}
                        data-testid="reconcile-later"
                    >
                        {#if canFinish}<span class="sm:hidden">Later</span><span class="max-sm:hidden">Save for later</span>{:else}Back{/if}
                    </button>
                    {#if canFinish}
                        <button
                            bind:this={finishButton}
                            type="button"
                            class={["btn btn-sm", sheet.matches ? "btn-success" : ""]}
                            disabled={!sheet.matches || sheet.finishing}
                            aria-describedby="reconcile-standing"
                            onclick={finish}
                            onkeydown={ignoreRepeats}
                            data-testid="reconcile-finish"
                        >
                            {#if sheet.finishing}<span class="loading loading-xs loading-spinner"></span>{/if}
                            Finish <kbd class="font-sans opacity-80" aria-hidden="true">⌘↵</kbd>
                        </button>
                    {/if}
                </div>
            </div>
            {#if sheet.notice !== null}
                <div class="flex items-start gap-3 border-t border-base-300 px-4 py-2 text-sm" role="alert" data-testid="reconcile-notice">
                    <span class="grow">{sheet.notice}</span>
                    <button type="button" class="btn btn-ghost btn-xs" onclick={() => sheet.dismissNotice()}>OK</button>
                </div>
            {/if}
            {#if sheet.error !== null}
                <div class="flex items-start gap-3 border-t border-base-300 px-4 py-2 text-sm text-error-text" role="alert" data-testid="reconcile-unread">
                    <span class="grow break-words">Your books couldn't be read again, so this may be out of date. {asSentence(sheet.error)}</span>
                    <button type="button" class="btn btn-xs" disabled={sheet.loading} onclick={() => void sheet.refresh()}>Try again</button>
                </div>
            {/if}
            <div
                id="reconcile-standing"
                class={[
                    "flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-base-300 px-4 py-2 text-sm",
                    off && (adjusting || (sheet.helpOpen && exact === null)) && "hidden",
                ]}
                data-testid="reconcile-standing"
            >
                {#if sheet.matches}
                    <span>
                        <strong class="font-semibold">Everything matches:</strong>
                        {count === 0
                            ? "nothing moved, and that is what your statement says."
                            : `${plural(count, "entry adds", "entries add")} up to your statement.`}
                    </span>
                    {#if left > 0}
                        <span class="text-base-content/80">
                            {left === 1
                                ? "1 entry hasn't reached the bank yet. We'll keep track of it."
                                : `${plural(left, "entry", "entries")} haven't reached the bank yet. We'll keep track of them.`}
                        </span>
                    {/if}
                {:else if exact !== null}
                    <span class="grow">{EXACT[exact.which]} come to your statement exactly.</span>
                    <button
                        type="button"
                        class="btn btn-primary btn-xs"
                        onclick={() => exact !== null && sheet.replace(exact.ids)}
                        data-testid="reconcile-exact"
                    >
                        Tick {exact.ids.length === 1 ? "it" : `those ${exact.ids.length.toLocaleString("en-US")}`}
                        <kbd class="font-sans opacity-80" aria-hidden="true">y</kbd>
                    </button>
                    {@render adjustButton()}
                {:else if difference !== null}
                    <span class="grow">{count === 0 ? "Tick each entry that is on the statement." : `Still off by ${money(size(difference))}.`}</span>
                    <div class="flex flex-wrap items-center gap-1">
                        <button type="button" class="btn btn-xs" aria-expanded={sheet.helpOpen} onclick={() => sheet.openHelp()} data-testid="reconcile-why">
                            Help me find it <kbd class="kbd kbd-xs">f</kbd>
                        </button>
                        {@render adjustButton()}
                    </div>
                {/if}
            </div>
            {#if adjusting && off && difference !== null}
                <AdjustForm {session} {difference} onWrite={writeOff} onClose={closeAdjust} />
            {:else if sheet.helpOpen && off && difference !== null}
                <HelpPanel commodity={session.commodity} {difference} {ideas} onFix={apply} onClose={() => sheet.closeHelp()} adjust={adjustButton} />
            {/if}
        </div>
    </div>
    <div
        class="z-20 -mb-3 flex flex-wrap items-center gap-2 bg-base-100 py-2 sm:sticky"
        style:top="calc(var(--reconcile-bar-top) + {barHeight}px)"
        bind:clientHeight={toolsHeight}
    >
        <label class="input grow input-sm sm:max-w-72">
            <svg viewBox="0 0 24 24" class="size-4 text-muted" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                <circle cx="11" cy="11" r="7" /><path d="m20 20-4-4" stroke-linecap="round" />
            </svg>
            <input
                bind:this={finder}
                bind:value={query}
                oninput={searched}
                type="text"
                autocomplete="off"
                placeholder="Payee or amount"
                aria-label="Find an entry by payee or amount"
                onkeydown={findKey}
                data-testid="reconcile-find"
            />
            <kbd class="kbd kbd-xs">/</kbd>
        </label>
        {#if fromBank.length > 0}
            <button
                type="button"
                class="btn btn-sm"
                onclick={() =>
                    sheet.set(
                        fromBank.map((row) => row.id),
                        true
                    )}
                data-testid="reconcile-from-bank"
            >
                Tick the {fromBank.length === 1 ? "one" : fromBank.length.toLocaleString("en-US")} that came from your bank
            </button>
        {/if}
        <button
            type="button"
            class="btn btn-ghost btn-sm"
            onclick={tickAll}
            disabled={drawnTickable.length === 0}
            title={hint(allTicked ? "Untick all shown" : "Tick all shown", "A")}
        >
            {allTicked ? "Untick all" : "Tick all"}
        </button>
        {#if canFinish && editing.canEdit}
            <button
                type="button"
                class="btn btn-ghost btn-sm"
                onclick={() => addMissing()}
                title={hint("Add an entry the statement has and your books don't", "n")}
            >
                Add missing
            </button>
        {/if}
        <p class={said === null ? "sr-only" : "w-full text-sm"} role="status" data-testid="reconcile-said">{said ?? ""}</p>
    </div>

    {#if !canFinish}
        <p class="alert text-sm" data-testid="reconcile-readonly">
            These books are read-only here. You can check them against the statement, but nothing is written and your ticks go when you leave.
        </p>
    {/if}
    {#if sheet.lost.length > 0}
        <div class="alert flex flex-col items-start gap-2 text-sm alert-warning" role="alert" data-testid="reconcile-lost">
            <p>
                {sheet.lost.length === 1 ? "An entry you had ticked" : `${plural(sheet.lost.length, "entry", "entries")} you had ticked`} changed or went away since.
                The rest of your ticks are as you left them.
            </p>
            <ul class="list-disc pl-5">
                {#each sheet.lost.slice(0, 8) as gone (gone.id)}<li>
                        {shortDay(gone.date, today)} · {gone.description || "(no description)"} · {printed(gone.quantity)}
                    </li>{/each}
                {#if sheet.lost.length > 8}<li>and {(sheet.lost.length - 8).toLocaleString("en-US")} more</li>{/if}
            </ul>
            <button type="button" class="btn btn-sm" onclick={() => sheet.forgetLost()}>OK</button>
        </div>
    {/if}

    <div class="flex flex-col gap-4" bind:this={list} data-testid="reconcile-rows">
        {#each sections as section (section.key)}
            {@const fold = section.folded.length > 0}
            <section class="overflow-clip rounded-box border border-base-300" aria-label={searching ? "Found" : HEADS[section.key]} data-section={section.key}>
                {#if searching}
                    <h2 class="border-b border-base-300 bg-base-200 px-4 py-1.5 text-xs font-semibold text-muted">
                        {found.length === 0 ? "Nothing like that" : `${plural(found.length, "entry", "entries")} found`}
                    </h2>
                {:else if section.key !== "current" || sections.length > 1}
                    <h2 class="border-b border-base-300 bg-base-200 px-4 py-1.5 text-xs font-semibold text-muted">{HEADS[section.key]}</h2>
                {/if}
                {#if fold && !searching && section.key !== "after"}{@render foldLine(section)}{/if}
                {#each section.rows as row (row.id)}
                    {@const position = places.get(row.id) ?? 0}
                    {@const after = running.get(row.id)}
                    <TickRow
                        {row}
                        ticked={sheet.ticked.has(row.id)}
                        day={shortDay(row.date, today)}
                        amount={printed(row.quantity)}
                        negative={asPrinted(row.quantity, session.owed).m < 0n}
                        running={after === undefined ? null : printed(after)}
                        others={short(row)}
                        cursor={position === at}
                        canEdit={canEdit(row)}
                        redateTo={row.group === "after" && canEdit(row) ? shortDay(session.date, today) : null}
                        onToggle={() => toggleAt(position)}
                        onOpen={() => (cursor.to(position), openRow(row))}
                        onRedate={() => void redate(row)}
                    />
                {/each}
                {#if fold && (searching || section.key === "after")}{@render foldLine(section)}{/if}
            </section>
        {:else}
            <div class="rounded-box border border-base-300 p-6 text-sm" data-testid="reconcile-empty">
                There is nothing in {accountName(session.account)} on or before {longDay(session.date, today)} that isn't reconciled already.
            </div>
        {/each}
    </div>

    <div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted">
        {#if canFinish}
            <span data-testid="reconcile-kept">
                {#if sheet.kept === "failed"}<span class="text-error-text">Your ticks can't be kept on this device: {sheet.keptWhy}</span>
                {:else}{sheet.kept === "keeping" ? "Keeping your ticks…" : "Your ticks are kept on this device."}{/if}
            </span>
        {/if}
        {#if sure}
            <span class="flex items-center gap-2">
                Forget the date, the balance and every tick?
                <button type="button" class="btn btn-error btn-xs" onclick={() => ((sure = false), void sheet.startOver())}>Start over</button>
                <button type="button" class="btn btn-ghost btn-xs" onclick={() => (sure = false)}>Keep them</button>
            </span>
        {:else}
            <button type="button" class="link link-hover" onclick={() => (sure = true)}>Start over</button>
        {/if}
    </div>
</div>

{#snippet foldLine(section: Section)}
    <div
        class="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-base-300/70 px-4 py-2 text-sm text-base-content/80 last:border-b-0"
        data-testid="fold-{section.key}"
    >
        <span class="grow">{foldText(section)}</span>
        <button type="button" class="btn btn-ghost btn-xs" onclick={() => show(section.key)}>
            Show{section.folded.length > SHOW_STEP ? ` ${SHOW_STEP}` : ""}{searching ? " more" : ""}
        </button>
        {#if section.key !== "after" && !searching}
            {@const all = section.folded.every((row) => sheet.ticked.has(row.id))}
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                onclick={() =>
                    sheet.set(
                        section.folded.map((row) => row.id),
                        !all
                    )}
            >
                {all ? "Untick all" : "Tick all"}
            </button>
        {/if}
    </div>
{/snippet}
