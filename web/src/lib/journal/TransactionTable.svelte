<script lang="ts">
    // Virtualized transaction list: windowing over a scroll container
    // by prefix sums (lineGeometry.ts) — the rendered-row count is
    // bounded by viewport/pitch + overscan, independent of the row
    // count, which keeps 200k rows smooth. Desktop renders a daisyUI table with a
    // sticky header + spacer rows; narrow widths (<640px) render card-per-txn.
    //
    // The rows themselves are WINDOWED too: the journal view store
    // fetches 200-row blocks from the engine as the window reaches them, and a
    // row whose block has not arrived renders as a skeleton of the same height,
    // so the scroll geometry never moves under the user.
    //
    // Transfers: the engine serves a linked pair as ONE row. It
    // expands in place (▸, `l`) into its two halves, two more slots of the same
    // pitch (a layout override): `positionAt` maps a display slot to the
    // engine row (or half) it shows, and the cursor walks slots.
    //
    // The calendar takes the list's place when the filter says so:
    // the toolbar stays, the table's own keys stand down, and the toggle next
    // to the column menu switches between the two. Below the `md` breakpoint
    // there is no calendar: no toggle, no `v`, and a `cal=1` filter
    // (a link, a restored URL) shows its month as the list.
    //
    // Below `md` the list has no scroller of its own: the page
    // scrolls, and the window is worked out from where the list sits in the
    // viewport, so a phone has ONE scroll, not a list nested inside a page.
    // From `md` up the list scrolls inside its own box. The page around it fits
    // the window, except with Insights open (routes/+page.svelte): then it
    // scrolls as well, and a cursor move brings both along (`reveal`).
    import {tick, untrack} from "svelte";
    import {on} from "svelte/events";
    import {imeComposing} from "#ui/keys/ime.js";
    import {hint} from "#ui/keys/hint.svelte.js";

    import type {Transaction} from "#lib/domain/types.js";
    import type {JournalRow} from "#lib/journalView/types.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY, type Binding} from "#ui/keys/types.js";
    import {registerNativeActions, type NativeAction} from "#ui/native/bridge.svelte.js";
    import {rowMarker, type RowMarker} from "#lib/review/card.js";
    import {REVIEW_BUTTON} from "#lib/review/ui/buttons.js";
    import {reviewLaunch} from "#lib/review/ui/launch.svelte.js";
    import ReviewIcon from "#lib/review/ui/ReviewIcon.svelte";
    import ReviewSettings from "#lib/review/ui/ReviewSettings.svelte";
    import {editing} from "#lib/stores/editing.svelte.js";
    import {lastChange} from "#lib/stores/lastChange.svelte.js";
    import {filters, localToday} from "#lib/stores/filters.svelte.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {journalView} from "#lib/stores/journalView.svelte.js";
    import {findableClearing, olderLabel} from "#lib/matching/model.js";
    import {matches} from "#lib/stores/matches.svelte.js";
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {editorBinding} from "#lib/externalEditor/binding.js";
    import RecognitionButton from "#lib/accrual/ui/RecognitionButton.svelte";
    import {problems} from "#lib/stores/problems.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {goto} from "$app/navigation";
    import {reconcileHref} from "#lib/reconcile/href.js";
    import {rootPx} from "#ui/theme/scale.js";
    import {lazyListCursor} from "#ui/ui/listCursor.svelte.js";
    import CalendarView from "./CalendarView.svelte";
    import ColumnMenu from "./ColumnMenu.svelte";
    import {calendarFits, monthOf} from "./calendarModel";
    import {markReviewed} from "#lib/review/markReviewed.js";
    import {belowMd} from "#ui/ui/appWidth.svelte.js";
    import type {SwipeAction} from "#ui/components/swipe/swipe.js";
    import {swipeOpen} from "#ui/components/swipe/swipeOpen.svelte.js";
    import RecognitionGroupRow from "./RecognitionGroupRow.svelte";
    import {recognitionExpand} from "./recognitionExpand.svelte";
    import TransactionRow from "./TransactionRow.svelte";
    import TxnDetailSheet, {type DetailAction} from "./TxnDetailSheet.svelte";
    import {measureAccountColumn} from "./accountColumn.svelte";
    import {txnModal} from "./edit/modalState.svelte";
    import {quickEdit, quickFields, type QuickField, type QuickFields, type QuickTarget} from "./quickEdit.svelte";
    import {ENTRY_MOVED} from "./sameEntry";
    import {listInPlace, pageShift, type Band} from "./listInPage";
    import {buildLineLayout, lineGeometry, runLinesAt, type LineGeometry, type PositionOverride, type RowsMode} from "./lineGeometry";
    import {canGroup, legRowCount, transactionLegs} from "./legs";
    import {
        effectiveColumns,
        expandedWithin,
        LIST_GEOMETRY_REM,
        listGeometry,
        nextStatus,
        recognitionMonth,
        requestedRowsMode,
        TRANSFER_HALF_SLOTS,
    } from "./rowModel";
    import type {JournalAmounts} from "#lib/settings/uiPrefs.js";
    import {belowLg} from "#ui/ui/appWidth.svelte.js";

    /** Where the Find Matches docs live, for the disabled button's "how". */
    const MATCHING_DOCS = "https://zmre.github.io/ledgeline/journal/transfer-matching/";

    const OVERSCAN = 12;

    /**
     * The section's measured width in px; null until measured (the first
     * frame, and jsdom, which never measures), when the calendar is allowed.
     * Measured on the section rather than the list's scroller because the
     * calendar replaces the scroller, and the answer must not depend on which
     * of the two is showing.
     */
    let sectionWidth = $state<number | null>(null);
    /** Whether a month grid fits: at or above `md`, in rem at the live scale. */
    const calendarAllowed = $derived(sectionWidth === null || calendarFits(sectionWidth, rootPx()));
    /** The month calendar is showing instead of the list. */
    const calendar = $derived(filters.value.calendar === true && calendarAllowed);

    /** Below `md`: the page scrolls and the list scrolls with it (no inner scroller). */
    const pageScroll = $derived(belowMd());

    let section = $state<HTMLElement | null>(null);
    let scroller = $state<HTMLDivElement | null>(null);
    let scrollTop = $state(0);
    let viewportHeight = $state(600);
    let containerWidth = $state(1024);
    let headHeight = $state(0);
    // The page around the list's own scroller (from `md`): with Insights open
    // it is taller than the window, so it scrolls too.
    let pageY = $state(0);
    let pageLength = $state(0);
    /**
     * Whether the page has brought the list as far up as it goes. Until then
     * the list does not take the wheel or a finger: they move the page first,
     * and nobody is left scrolling a strip of list at the window's edge.
     */
    let inPlace = $state(true);

    // Rem row geometry at the live root size (`listGeometry`), so a zoom
    // re-derives the window, and EFFECT 2 re-anchors the cursor.
    const geometry = $derived(listGeometry(containerWidth, rootPx()));
    /** Out: whether the table draws Debit and Credit columns right now (bind it). */
    let {debitCreditShown = $bindable(false)}: {debitCreditShown?: boolean} = $props();

    const mode = $derived(geometry.mode);
    const pitch = $derived(geometry.pitch);
    const rowHeight = $derived(geometry.rowHeight);
    const topInset = $derived(geometry.topInset);
    // The sticky <thead> paints over the top of the viewport in table mode; card
    // mode has no header at all.
    const headroom = $derived(mode === "card" ? 0 : headHeight);
    /** Rows the filter keeps; 0 until the engine has said. */
    const total = $derived(journalView.total ?? 0);
    // A pinned running balance: the account the rows were fetched
    // for — the view's, not the filter bar's, so the columns appear and go
    // with the rows that fill them.
    const pinned = $derived(journalView.query?.pin?.account ?? null);

    // Posting lines. The settings ask for a rows mode: compact (one
    // line each, today's list), auto (a header plus a line per posting for
    // anything that is not a simple flow) or detail (every transaction, `d`,
    // and always with Debit and Credit). Cards never change.
    const requestedRows: RowsMode = $derived(requestedRowsMode(settings));
    // Auto and detail need the engine's line counts for rows not loaded yet:
    // ask for them only then, and stop (dropping them) otherwise.
    $effect(() => {
        const want = mode === "table" && requestedRows !== "compact";
        untrack(() => journalView.setWantLayout(want));
    });
    $effect(() => () => journalView.setWantLayout(false));
    /**
     * The layout the table is drawn by, or null. The store keeps the
     * previous generation's layout until the fresh one lands (an edit, a
     * recognition month opening), so it is null only before the first layout
     * of a list has arrived: a new filter, or auto/detail just switched on
     * from compact. Until then the list is drawn as it was, compact, rather
     * than drawing rows the geometry has no heights for. So a `d` from
     * compact rows changes the list once, when the counts arrive, and an edit
     * never flashes the list back to compact and out again.
     */
    const viewLayout = $derived(mode === "table" && requestedRows !== "compact" ? journalView.layout : null);
    /** The rows mode the table DRAWS: the requested one once its layout is in. */
    const rowsMode: RowsMode = $derived(viewLayout === null ? "compact" : requestedRows);
    /**
     * Debit and Credit, unless a running balance is pinned below `lg`,
     * where four amount columns do not fit: then signed, and the
     * Amount header says why.
     */
    const amountsFallback = $derived(settings.journalAmounts === "debitCredit" && pinned !== null && belowLg());
    const amountsStyle: JournalAmounts = $derived(mode === "table" && settings.journalAmounts === "debitCredit" && !amountsFallback ? "debitCredit" : "signed");
    const debitCredit = $derived(amountsStyle === "debitCredit");

    /**
     * The one account the list is a register of: it is on every row, so the
     * rows' accounts leave it out and the heading says so. Not while every
     * posting is asked for, which includes its own.
     */
    const registerOf = $derived(mode === "table" && requestedRows === "detail" ? null : journalView.registerOf);
    /** {@link registerOf} for `slot`: the halves of an opened transfer show both their accounts. */
    const registerFor = (slot: Slot): string | null => (slot.half === null ? registerOf : null);

    /**
     * `l` and `L` on ordinary transactions, by engine position:
     * shown or not, and grouped by account or not. Page state, cleared by a
     * new filter. An entry whose position no longer holds that transaction
     * (a write moved rows) quietly stops applying.
     */
    interface TxnToggle {
        index: number;
        open: boolean;
        grouped: boolean;
    }
    let txnToggles = $state.raw<ReadonlyMap<number, TxnToggle>>(new Map());
    /** The polite live region's message for a mode or toggle change (`d`, `l`, `L`). */
    let notice = $state("");

    /** A row that is one transaction of its own: not a transfer pair, not a recognition month. */
    const ordinaryRow = (row: JournalRow | null): row is JournalRow => row !== null && row.transfer === undefined && row.recognitionGroup === undefined;
    /** The toggle at `position` while it still describes the row there, else undefined. */
    function toggleAt(position: number, row: JournalRow | null): TxnToggle | undefined {
        const toggle = txnToggles.get(position);
        return toggle !== undefined && row !== null && row.txn.index === toggle.index ? toggle : undefined;
    }
    /** Rows `txn`'s posting lines take, as this client draws them. */
    const clientLines = (txn: Transaction, grouped: boolean): number => legRowCount(transactionLegs(txn, {amounts: amountsStyle, grouped}).lines);
    /** An expanded transfer's half is drawn by the current mode. */
    const halfLines = (half: JournalRow): number =>
        rowsMode === "detail" || (rowsMode === "auto" && half.compact !== true) ? clientLines(half.txn, false) : 0;

    /**
     * The expanded transfer rows, by engine position and the link they showed.
     * One that no longer shows that link there (an unlink, a write that moved
     * rows) quietly closes; one whose block is still loading stays open, so
     * the geometry does not jump while it loads.
     */
    let expanded = $state.raw<{position: number; matchId: string}[]>([]);
    const openPositions = $derived(
        expandedWithin(
            expanded
                .filter(({position, matchId}) => {
                    const row = journalView.rowAt(position);
                    return row === null || row.transfer?.matchId === matchId;
                })
                .map(({position}) => position),
            total
        )
    );
    /**
     * Where every display slot sits: every row, plus two for each expanded
     * transfer. Rebuilt only when the rows or the expansions change; a zoom
     * just re-measures it. Cards and compact rows pass no layout runs, so
     * every slot is one pitch.
     */
    // Overrides apply to loaded rows only: an expanded transfer's halves
    // (each its own slot, drawn by the mode) and the `l`/`L` toggles.
    const overrides = $derived.by((): ReadonlyMap<number, PositionOverride> => {
        // An expanded transfer is one line over its halves, in every mode.
        const transfers = openPositions.map((position): [number, PositionOverride] => {
            const halves = journalView.rowAt(position)?.transfer?.halves;
            return [position, {lines: 0, extraSlots: halves === undefined ? TRANSFER_HALF_SLOTS.extraSlots : halves.map(halfLines)}];
        });
        const toggled =
            mode !== "table"
                ? []
                : [...txnToggles].flatMap(([position, toggle]): [number, PositionOverride][] => {
                      const row = journalView.rowAt(position);
                      if (openPositions.includes(position) || position >= total || !ordinaryRow(row) || toggleAt(position, row) === undefined) return [];
                      return [[position, {lines: toggle.open ? clientLines(row.txn, toggle.grouped) : 0}]];
                  });
        return new Map([...transfers, ...toggled]);
    });
    const layout = $derived(buildLineLayout({total, runs: viewLayout?.runs ?? null, mode: rowsMode, overrides}));
    const slotGeometry = $derived(lineGeometry(layout, {header: pitch, line: LIST_GEOMETRY_REM.linePitch * rootPx(), rowHeight}));
    /** Display slots: every row, plus two for each expanded transfer. */
    const shown = $derived(layout.slots);
    const win = $derived(slotGeometry.window(scrollTop, viewportHeight, OVERSCAN));

    interface Slot {
        /** The display slot. */
        at: number;
        /** The engine row it belongs to. */
        position: number;
        /** Which half of that (transfer) row it shows, or null for the row itself. */
        half: number | null;
        /** The engine row, or null while its block loads (a skeleton). */
        row: JournalRow | null;
        /** What the slot renders: the row, or the half. */
        shows: JournalRow | null;
    }
    function slotFor(at: number): Slot {
        const {position, half} = layout.positionAt(at);
        const row = journalView.rowAt(position);
        const shows = half === null ? row : (row?.transfer?.halves[half] ?? null);
        return {at, position, half, row, shows};
    }
    /** One slot per rendered position. */
    const visible = $derived.by((): Slot[] => {
        const slots: Slot[] = [];
        for (let at = win.start; at < win.end; at += 1) slots.push(slotFor(at));
        return slots;
    });
    /** Svelte `{#each}` key: the transaction once loaded (a half by its row's), else its slot (a skeleton never collides with a tindex). */
    // A recognition group row carries its month's latest entry as
    // its `txn`, and that entry follows it as a row of its own when the month
    // is expanded: the group keys on its month.
    const slotKey = (slot: Slot): string =>
        slot.row === null || slot.shows === null
            ? `p${slot.at}`
            : slot.half !== null
              ? `h${slot.row.txn.index}-${slot.half}`
              : slot.row.recognitionGroup !== undefined
                ? `g${slot.row.recognitionGroup.month}`
                : `t${slot.row.txn.index}`;

    // Ask for the rows the window covers. Keyed on the window and on the view's
    // QUERY (a generation change re-reads the same window), deliberately NOT on
    // the rows themselves — an effect that refetched whenever a block landed
    // would chase its own tail.
    $effect(() => {
        void journalView.query;
        const {start, end} = win;
        untrack(() => journalView.ensure(start, end));
    });
    /** Auto and detail keep Accounts and Amount on (the View menu disables them); cards keep the user's columns. */
    const columns = $derived(mode === "table" ? effectiveColumns(settings.columns, requestedRows) : settings.columns);
    // Tell the page whether Debit and Credit columns are drawn, so the footer
    // totals them exactly when they are on screen.
    $effect(() => {
        debitCreditShown = debitCredit && columns.amount;
    });

    // Review: the badges' counts come with the view's summary
    // (they ignore the filter); the stripes' window test runs here, against
    // each row's date, so changing the setting needs no refetch.
    const reviewCounts = $derived(journalView.summary?.review ?? null);
    const unknownCount = $derived(reviewCounts?.unknown ?? 0);
    const recentCount = $derived(reviewCounts?.unreviewedRecent ?? 0);
    const today = localToday();
    const markerOf = (row: JournalRow): RowMarker => rowMarker(row, today, settings.reviewMaxDays, settings.reviewMarkers);
    let reviewMenuOpen = $state(false);
    /** The narrow toolbar's Review menu badge: everything its three items would open. */
    const reviewTotal = $derived(unknownCount + recentCount + matches.count);

    /** Open a review run — the review keys are disabled exactly when the button is. */
    function launchReview(kind: "unknowns" | "recents"): void {
        if (!editing.canEdit || (kind === "unknowns" ? unknownCount : recentCount) === 0) return;
        reviewMenuOpen = false;
        reviewLaunch.open(kind);
    }
    // Its two columns count toward `colCount`, so skeleton and spacer rows
    // span them and the layout does not jump; so do Debit and Credit (two
    // amount columns).
    const colCount = $derived(Object.values(columns).filter(Boolean).length + (debitCredit && columns.amount ? 1 : 0) + (pinned === null ? 0 : 2));

    // The keyboard cursor.
    //
    // Pure visual state, NOT DOM focus. A roving tabindex over a virtualized list
    // is a focus-loss machine: scroll the cursored row out and Svelte unmounts
    // it, the browser drops focus to <body>, and the keybindings die with nothing
    // on screen to explain why. `<tr>` is also not interactive, so making it
    // focusable is exactly the shape that trips `a11y_interactive_supports_focus`
    // in a codebase with no `svelte-ignore` comments.
    const cursor = lazyListCursor<Transaction>(
        () => shown,
        (at) => slotFor(at).shows?.txn ?? null,
        (txn) => txn.index
    );
    /** The transaction `x` has armed for deletion, or null. */
    let armedDelete = $state<Transaction | null>(null);
    // Its index is only good in the journal it was armed in. A refresh that
    // changed anything disarms it: pressing `x` again is cheap, deleting the
    // wrong transaction is not.
    function disarmDelete(): void {
        if (armedDelete === null) return;
        armedDelete = null;
        editing.reportFailure({kind: "conflict", message: ENTRY_MOVED});
    }
    $effect(() => {
        void journal.generation;
        untrack(disarmDelete);
    });

    const announcement = $derived.by(() => {
        if (cursor.index === -1) return "";
        const txn = cursor.item;
        if (txn === null) return `Row ${cursor.index + 1} of ${shown}. Loading.`;
        return `Row ${cursor.index + 1} of ${shown}. ${txn.date}, ${txn.description || "no description"}.`;
    });

    /**
     * Bring row `position` into view.
     *
     * `nearest` for cursor moves — j and k must not throw the page around.
     * `center` for arriving from somewhere else (the problems drawer), where
     * context around the target is what you want.
     */
    function reveal(position: number, how: "center" | "nearest"): void {
        revealInList(position, how);
        revealInPage(position);
    }

    /** `reveal`'s first half: the list's own scroll (below `md`, the page's). */
    function revealInList(position: number, how: "center" | "nearest"): void {
        if (position < 0) return;
        const top =
            how === "center"
                ? // `topInset + headroom`, because rows begin below the sticky
                  // header in content coordinates. `centerOffset` itself is
                  // unchanged — it is simply being given the right origin now.
                  slotGeometry.centerOffset(position, viewportHeight, topInset + headroom)
                : slotGeometry.nearestOffset(scrollTop, position, viewportHeight, headroom, topInset);
        if (top === scrollTop) return;
        scrollListTo(top);
    }

    /**
     * What covers the top of the viewport in page-scroll mode: the HTML header,
     * or the iOS app's native bar. The layout keeps the root's
     * `scroll-padding-top` equal to exactly that, so it is read from there.
     */
    function topCover(): number {
        const value = Number.parseFloat(getComputedStyle(document.documentElement).scrollPaddingTop);
        return Number.isFinite(value) ? value : 0;
    }

    /** Scroll so that list offset `top` sits at the top of what is visible: the list's box, or the page. */
    function scrollListTo(top: number): void {
        applyScroll(top);
        scrollTop = top;
        void holdScroll(top);
    }

    function applyScroll(top: number): void {
        if (scroller === null) return;
        if (pageScroll) window.scrollTo({top: window.scrollY + scroller.getBoundingClientRect().top - topCover() + top});
        else scroller.scrollTop = top;
    }

    /**
     * Scroll to `top` again once its rows are in. While they are swapped the
     * list is briefly shorter, and WebKit cuts the scroll to that length: `G`
     * stopped rows short of the end. Skipped when something else has scrolled
     * the list since.
     */
    async function holdScroll(top: number): Promise<void> {
        await tick();
        if (scrollTop === top) applyScroll(top);
    }

    /** Where slot `position` is in the window, or null with no list to be in. */
    function bandOf(position: number): Band | null {
        if (scroller === null || position < 0) return null;
        // Below `md` the box itself moves with the page, and has no scroll of its own.
        const scrolled = pageScroll ? 0 : scrollTop;
        const top = scroller.getBoundingClientRect().top + topInset + headroom + slotGeometry.offsetOf(position) - scrolled;
        return {top, bottom: top + slotGeometry.heightOf(position)};
    }

    /**
     * `reveal`'s second half: the list shows the row, so make sure the window
     * shows the list. Below `md` this is what brings up a list that starts
     * under the fold; its own arithmetic counts from a list already at the top.
     */
    function revealInPage(position: number): void {
        const row = bandOf(position);
        if (row === null || scroller === null || section === null) return;
        // A row taller than the list ends, on screen, where the list does.
        const bottom = Math.min(row.bottom, scroller.getBoundingClientRect().bottom);
        const shift = pageShift({top: row.top, bottom}, section.getBoundingClientRect().top, topCover(), window.innerHeight);
        if (shift === 0) return;
        window.scrollBy({top: shift});
        readPage();
    }

    /** Read the page's scroll: where it is, and whether the list has reached its place. */
    function readPage(): void {
        if (section === null) return;
        pageY = window.scrollY;
        const pageLeft = document.documentElement.scrollHeight - window.innerHeight - window.scrollY;
        inPlace = listInPlace(section.getBoundingClientRect().top, topCover(), pageLeft);
    }

    $effect(() => {
        if (pageScroll || scroller === null) return;
        untrack(readPage);
        window.addEventListener("scroll", readPage, {passive: true});
        window.addEventListener("resize", readPage);
        // <body> is as long as the page: it grows when Insights' figures land
        // or its rows wrap, which moves the list with no scroll event.
        const observer =
            typeof ResizeObserver === "undefined"
                ? null
                : new ResizeObserver(() => {
                      pageLength = document.body.clientHeight;
                      readPage();
                  });
        observer?.observe(document.body);
        return () => {
            window.removeEventListener("scroll", readPage);
            window.removeEventListener("resize", readPage);
            observer?.disconnect();
        };
    });

    // A cursor on screen stays on screen when the layout moves under it: the
    // window resized, Insights loaded or wrapped above the list. One the reader
    // had scrolled away from is left where it is. `cursorSeen` is therefore
    // read BEFORE the effect below brings it up to date.
    let cursorSeen = false;
    $effect(() => {
        void viewportHeight;
        void pageLength;
        untrack(() => {
            if (!pageScroll && cursorSeen) reveal(cursor.index, "nearest");
        });
    });
    $effect(() => {
        void cursor.index;
        void scrollTop;
        void pageY;
        untrack(() => {
            const row = pageScroll ? null : bandOf(cursor.index);
            const box = scroller?.getBoundingClientRect();
            if (row === null || box === undefined) {
                cursorSeen = false;
                return;
            }
            // A resize can scroll the page too (Insights is shorter in a
            // shorter window), and says so before the new sizes are in. The
            // effect above still needs to know what was on screen before it.
            if (scroller?.clientHeight !== viewportHeight || document.body.clientHeight !== pageLength) return;
            // The row's first line: a tall band counts from its header.
            const top = Math.max(topCover(), box.top + headroom);
            const bottom = Math.min(window.innerHeight, box.bottom);
            cursorSeen = row.top >= top - 1 && row.top + rowHeight <= bottom + 1;
        });
    });

    /** Keep the cursor's row in the list's view after its rows changed height, and in the window's if it was on screen. */
    function resettleCursor(): void {
        if (cursorSeen) reveal(cursor.index, "nearest");
        else revealInList(cursor.index, "nearest");
    }

    // Page-scroll mode: the window follows the page's scroll, in list
    // coordinates — how far the list's top has gone up under the cover — and
    // the viewport is the window less the cover.
    $effect(() => {
        if (!pageScroll || scroller === null) return;
        const list = scroller;
        const update = (): void => {
            const cover = topCover();
            scrollTop = Math.max(0, cover - list.getBoundingClientRect().top);
            viewportHeight = Math.max(0, window.innerHeight - cover);
        };
        update();
        window.addEventListener("scroll", update, {passive: true});
        window.addEventListener("resize", update);
        return () => {
            window.removeEventListener("scroll", update);
            window.removeEventListener("resize", update);
        };
    });

    function moveCursor(delta: number): void {
        cursor.move(delta);
        reveal(cursor.index, "nearest");
    }

    /**
     * Whether the cursored row is an entry made from included CSV data, which
     * nothing here can change. Its details then open, which say so and name
     * the file: a key that did nothing would not.
     */
    function showsReadOnly(): boolean {
        if (cursor.item?.csv === undefined) return false;
        const shows = slotFor(cursor.index).shows;
        if (shows !== null) openDetail(shows);
        return true;
    }

    /** What slot `at` lets you edit in place: nothing in a card, and a recognition month is not one transaction. */
    function quickFieldsAt(at: number): QuickFields {
        const slot = at === -1 ? null : slotFor(at);
        if (mode !== "table" || slot === null || slot.shows === null || standsForMonth(slot)) return {description: false, account: null};
        return quickFields(quickEdit.shown(slot.shows.txn), columns, !slotExpanded(at) && slot.shows.transfer === undefined, registerFor(slot));
    }

    /** Edit a field of the cursored row in place, or the whole transaction where the row has no such field. */
    function quickEditCursor(focus: QuickField): void {
        const slot = cursor.index === -1 ? null : slotFor(cursor.index);
        if (slot === null || slot.shows === null || !editing.canEdit || showsReadOnly()) return;
        const fields = quickFieldsAt(cursor.index);
        const here = focus === "description" ? fields.description : fields.account !== null;
        reveal(cursor.index, "nearest");
        if (here) quickEdit.open({...fields, txn: slot.shows.txn, half: isNested(slot), focus});
        else openWhole(slot);
    }

    /** A slot that stands for a month of recognition entries, not for one transaction. */
    const standsForMonth = (slot: Slot): boolean => slot.half === null && slot.row?.recognitionGroup !== undefined;

    /** Open the editor on `slot`'s transaction, once any edit of it has been saved. An entry made from CSV data opens its details. */
    function openWhole(slot: Slot): void {
        const shows = slot.shows;
        if (shows === null || standsForMonth(slot)) return;
        if (shows.txn.csv !== undefined) openDetail(shows);
        else if (editing.canEdit) quickEdit.afterSave(() => txnModal.openEdit(shows.txn.index));
    }

    // The mouse. One click selects the row it lands on, and on a field opens it
    // (the row's own buttons do that); a second one opens the whole transaction.
    // The second click is found here and not by `dblclick`: the first may have
    // put a field under the pointer, and engines differ on whether two clicks on
    // two elements are a double one.

    /** How far apart in time (ms) and place (px) two clicks can be and still be a double one. */
    const DOUBLE_CLICK = {within: 500, near: 4};
    let lastClick: {at: number; x: number; y: number; time: number; opened: QuickTarget | null} | null = null;
    /** The open fields before the click being handled. */
    let openBefore: QuickTarget | null = null;

    const within = (target: EventTarget | null, selector: string): HTMLElement | null =>
        target instanceof Element ? target.closest<HTMLElement>(selector) : null;

    /** A press on the row being edited, outside its fields, keeps the focus, so the row holds still until the click. */
    function onListPress(event: MouseEvent): void {
        if (within(event.target, "[data-quick-editing]") !== null && within(event.target, "input") === null) event.preventDefault();
    }

    /** Before a control in the row being edited acts: save first, then click it again. */
    function beforeListClick(event: MouseEvent): void {
        openBefore = quickEdit.target;
        const button = within(event.target, "button, a");
        if (button === null || !quickEdit.changed || within(button, "[data-quick-editing]") === null) return;
        if (within(button, "[data-quick-edit], [data-quick-open]") !== null) return;
        event.stopPropagation();
        event.preventDefault();
        quickEdit.save();
        quickEdit.afterSave(() => button.isConnected && button.click());
    }

    function onListClick(event: MouseEvent): void {
        const at = slotOfTarget(event.target);
        if (mode !== "table" || at === null || within(event.target, "[data-quick-strip]") !== null) return;
        const inField = within(event.target, "[data-quick-edit]") !== null;
        const opens = within(event.target, "[data-quick-open]") !== null;
        cursor.to(at);
        // Anywhere else on its row, a click ends the edit, as one outside it does.
        if (!inField && !opens && quickEdit.target === openBefore) quickEdit.save();
        if (!inField && !opens && within(event.target, "button, a, input, label") !== null) {
            lastClick = null;
            return;
        }
        const before = lastClick;
        const second =
            before !== null &&
            before.at === at &&
            (event.detail === 2 || event.timeStamp - before.time < DOUBLE_CLICK.within) &&
            Math.hypot(event.clientX - before.x, event.clientY - before.y) <= DOUBLE_CLICK.near;
        if (!second) {
            const opened = quickEdit.target === openBefore ? null : quickEdit.target;
            lastClick = {at, x: event.clientX, y: event.clientY, time: event.timeStamp, opened};
            return;
        }
        lastClick = null;
        // In a field that was already open, it selects a word.
        if (inField && before.opened === null) return;
        quickEdit.cancel();
        openWhole(slotFor(at));
    }

    /** Enter saves the row's open fields and Escape leaves them, unless the field took the key for itself (a list of accounts is open). */
    function onListKeydown(event: KeyboardEvent): void {
        // A key between two clicks makes them two.
        lastClick = null;
        if (event.defaultPrevented || imeComposing(event) || within(event.target, "[data-quick-edit]") === null) return;
        const act = event.key === "Escape" ? quickEdit.cancel : event.key === "Enter" && within(event.target, "input") !== null ? quickEdit.save : null;
        if (act === null) return;
        event.preventDefault();
        act();
    }

    /** The list hears its rows' clicks and keys (`on`, so a row's own controls hear them first). */
    function listenToRows(node: HTMLElement): () => void {
        const stops = [
            on(node, "mousedown", onListPress),
            on(node, "click", beforeListClick, {capture: true}),
            on(node, "click", onListClick),
            on(node, "keydown", onListKeydown),
        ];
        return () => stops.forEach((stop) => stop());
    }

    async function cycleStatus(): Promise<void> {
        const txn = cursor.item;
        if (txn === null || !editing.canEdit || showsReadOnly()) return;
        const reconciled = slotFor(cursor.index).shows?.reconciled === true;
        await quickEdit.saved();
        const result = await editing.setStatus(quickEdit.shown(txn), txn.status, nextStatus(txn.status), reconciled);
        // The engine reassigns tindex on write, so re-anchor by position.
        cursor.reanchor();
        if (!result.ok && result.failure.kind !== "conflict") editing.reportFailure(result.failure);
    }

    /** `x` arms, a second `x` confirms. Two-step, matching the popup's delete and IfBlockCard's remove. */
    function armOrConfirmDelete(): void {
        const txn = cursor.item;
        if (txn === null || !editing.canEdit || showsReadOnly()) return;
        armedMatch = null;
        if (armedDelete !== null && armedDelete.index === txn.index) void confirmDelete();
        else armedDelete = txn;
    }

    async function confirmDelete(): Promise<void> {
        const txn = armedDelete;
        if (txn === null) return;
        armedDelete = null;
        const result = await editing.remove(txn);
        cursor.reanchor();
        if (!result.ok && result.failure.kind !== "conflict") editing.reportFailure(result.failure);
    }

    // Touch: the narrow cards' swipes, the detail sheet a
    // tap opens (the whole transaction, then Edit and Mark reviewed), and a
    // long press straight to Edit. Each action is something the toolbar or the
    // keys already do; Delete arms the same confirm `x` does and never deletes
    // outright.
    let rowMenu = $state.raw<JournalRow | null>(null);

    function armDelete(txn: Transaction): void {
        armedMatch = null;
        armedDelete = txn;
    }

    async function reviewRow(txn: Transaction): Promise<void> {
        const result = await markReviewed(txn, today);
        if (!result.ok && result.failure.kind !== "conflict") editing.reportFailure(result.failure);
    }

    /**
     * A card's swipes: right marks it reviewed when it carries the faint
     * "unreviewed" stripe (the rows Check new entries would pick up), else edits
     * it; left reveals Edit and Delete. A long press is a shortcut to Edit.
     */
    function swipeFor(shows: JournalRow): {leading: SwipeAction; trailing: SwipeAction[]; onLongPress: () => void} {
        const txn = shows.txn;
        const edit: SwipeAction = {label: "Edit", tone: "info", run: () => txnModal.openEdit(txn.index), testid: "swipe-edit"};
        const leading: SwipeAction =
            markerOf(shows) === "unreviewed" ? {label: "Reviewed", tone: "success", run: () => void reviewRow(txn), testid: "swipe-reviewed"} : edit;
        return {
            leading,
            trailing: [edit, {label: "Delete", tone: "error", run: () => armDelete(txn), testid: "swipe-delete"}],
            onLongPress: () => {
                swipeOpen.set(null);
                txnModal.openEdit(txn.index);
            },
        };
    }

    /** Open a card's detail sheet: a tap, or the description button. */
    function openDetail(shows: JournalRow): void {
        swipeOpen.set(null);
        rowMenu = shows;
    }

    /**
     * The detail sheet's buttons for `shows`: Edit, and Mark reviewed when it
     * applies; each closes the sheet first. Everything else a row offers
     * (status, matching, delete) lives in the editor, the swipes and the keys.
     */
    function detailActions(shows: JournalRow): DetailAction[] {
        const txn = shows.txn;
        if (!editing.canEdit || txn.csv !== undefined) return [];
        const item = (label: string, action: () => void, extra: Partial<DetailAction> = {}): DetailAction => ({label, run: () => fromMenu(action), ...extra});
        const edit = item("Edit", () => txnModal.openEdit(txn.index), {tone: "primary", testid: "detail-edit"});
        return !shows.reviewed && !shows.unknown && shows.reconciled !== true
            ? [edit, item("Mark reviewed", () => void reviewRow(txn), {testid: "detail-reviewed"})]
            : [edit];
    }

    /** A transfer row's two real accounts, for the sheet's note. */
    function transferNote(shows: JournalRow): string | null {
        const transfer = shows.transfer;
        if (transfer === undefined) return null;
        return `Transfer: ${transfer.from.account ?? transfer.from.label ?? "?"} → ${transfer.to.account ?? transfer.to.label ?? "?"}`;
    }

    function closeRowMenu(): void {
        rowMenu = null;
    }

    /** Run a menu item: the menu closes first, so an overlay it opens is on top. */
    function fromMenu(action: () => void): void {
        rowMenu = null;
        action();
    }

    /** Expand or collapse the transfer row at engine `position`; anything else is left alone. */
    function toggleTransfer(position: number): void {
        const matchId = journalView.rowAt(position)?.transfer?.matchId;
        if (matchId === undefined) return;
        const open = openPositions.includes(position);
        const before = cursor.index === -1 ? null : slotFor(cursor.index);
        expanded = open ? expanded.filter((entry) => entry.position !== position) : [...expanded, {position, matchId}];
        // The cursor stays on what it showed: a half that folds away hands it
        // to its row, and a row below the toggle moves by the two halves.
        if (before === null) return;
        if (open && before.position === position) cursor.to(layout.slotOf(position));
        else if (before.position > position) cursor.move(open ? -2 : 2);
    }

    /**
     * `l` on a transfer row (or one of its halves): expand or collapse it. On a
     * recognition group row (or one of its shown entries), the month. On any
     * other transaction (table only), show or hide its posting lines.
     */
    function toggleCursorTransfer(): void {
        if (cursor.index === -1) return;
        const slot = slotFor(cursor.index);
        if (slot.half === null && slot.row !== null && cursorMonth(slot.row) !== null) toggleGroupAt(slot.position, slot.row);
        else if (togglableSlot(slot)) toggleOpen(slot.position, slot.row as JournalRow);
        else toggleTransfer(slot.position);
        reveal(cursor.index, "nearest");
    }

    /** A slot `l` and `L` show or hide posting lines on: an ordinary transaction's own row, in the table. */
    function togglableSlot(slot: Slot): boolean {
        return mode === "table" && slot.half === null && ordinaryRow(slot.row) && cursorMonth(slot.row) === null;
    }

    /** Whether display slot `at` is drawn with its posting lines. */
    const slotExpanded = (at: number): boolean => at !== -1 && layout.linesOf(at) > 0;

    /**
     * Record `next` for the transaction at `position`, or forget it when it
     * says no more than the mode already does (shown as the mode would show
     * it, ungrouped).
     */
    function setToggle(position: number, row: JournalRow, open: boolean, grouped: boolean): void {
        const byMode = runLinesAt(viewLayout?.runs ?? null, position, rowsMode) > 0;
        const others = [...txnToggles].filter(([at]) => at !== position);
        txnToggles = new Map(!grouped && open === byMode ? others : [...others, [position, {index: row.txn.index, open, grouped}]]);
    }

    /** `l` on a transaction: show its posting lines, or fold them back into one line. */
    function toggleOpen(position: number, row: JournalRow): void {
        const open = !slotExpanded(layout.slotOf(position));
        setToggle(position, row, open, toggleAt(position, row)?.grouped ?? false);
        notice = open ? `Showing the postings of ${row.txn.description || "the transaction"}` : `One line for ${row.txn.description || "the transaction"}`;
    }

    /** `L`: one line per account, or every posting again. Grouping a one-line row shows it. */
    function toggleGrouped(position: number, row: JournalRow): void {
        if (!canGroup(row.txn)) return;
        const grouped = !(toggleAt(position, row)?.grouped ?? false);
        setToggle(position, row, grouped || slotExpanded(layout.slotOf(position)), grouped);
        notice = grouped ? "Grouped by account" : "Showing every posting";
    }

    /** `d`: every transaction's postings, or back to the Rows setting. */
    function toggleDetail(): void {
        const on = !settings.journalDetail;
        settings.journalDetail = on;
        notice =
            settings.journalAmounts === "debitCredit"
                ? "Debit and credit always show every posting"
                : on
                  ? "Showing every posting"
                  : settings.journalRows === "auto"
                    ? "Showing postings for split transactions only"
                    : "Showing one line per transaction";
    }

    // Recognition groups: a month of posted recognition entries
    // is one row, served by the engine; expanding it asks for the month again
    // (`expand=`) and the engine serves its entries right under it. The
    // expanded months are page state (`recognitionExpand`), cleared by a new
    // filter. Never with a pinned running balance: the engine groups nothing
    // then, and every entry is a row of its own.

    /** The month of an expanded group that `row` is an entry of, or null. */
    function memberMonth(row: JournalRow): string | null {
        if (pinned !== null || row.recognitionGroup !== undefined) return null;
        const month = recognitionMonth(row.txn);
        return month !== null && recognitionExpand.has(month) ? month : null;
    }

    /** Whether a slot's row is drawn under another one: a transfer's half, or an entry of an expanded month. */
    const isNested = (slot: Slot): boolean => slot.half !== null || (slot.shows !== null && memberMonth(slot.shows) !== null);

    /** The month `l` and Enter act on at `row`: its group's, or an expanded group's entry's. */
    function cursorMonth(row: JournalRow): string | null {
        return row.recognitionGroup?.month ?? memberMonth(row);
    }

    /**
     * Toggle the month of the group row (or shown entry) at engine `position`.
     * Collapsing from an entry hands the cursor to its group row (the nearest
     * loaded one above it); the group row itself never moves.
     */
    function toggleGroupAt(position: number, row: JournalRow): void {
        const month = cursorMonth(row);
        if (month === null) return;
        if (row.recognitionGroup === undefined && cursor.index !== -1) {
            for (let at = position - 1; at >= 0 && at >= position - 10_000; at -= 1) {
                const above = journalView.rowAt(at);
                if (above === null || above.recognitionGroup?.month === month) {
                    if (above !== null) cursor.to(layout.slotOf(at));
                    break;
                }
            }
        }
        recognitionExpand.toggle(month);
    }

    // Find Matches: the badge counts the proposals, read in step
    // with the journal and the match settings.
    const matchCount = $derived(matches.count);
    /** Pairs past the lookback: the button stays usable for its Show all. */
    const olderCount = $derived(matches.older);
    const canOpenMatches = $derived(matchCount > 0 || olderCount > 0);
    const noClearing = $derived(matches.clearing === false);
    let matchMenuOpen = $state(false);
    const matchTip = $derived.by(() => {
        if (noClearing) {
            return "No clearing account is declared. Tag one in your accounts file — account transfers  ; clearing: — or tick “Clearing account” in Settings › Accounts.";
        }
        const older = olderLabel(olderCount);
        if (matchCount === 0) return older === null ? "No transfer halves to pair up" : `Nothing to pair in the lookback; ${older}`;
        return older === null ? hint("Find Matches", "m") : `${hint("Find Matches", "m")} · ${older}`;
    });
    $effect(() => {
        const serverUrl = settings.serverUrl;
        const generation = journal.generation;
        void settings.matchWindow;
        void settings.matchLookback;
        if (serverUrl === null || generation === null || !editing.canEdit) return;
        untrack(() => void matches.sync(serverUrl, generation));
    });
    /** The Recognition overlay: Due, Needs a schedule, Invoices. */
    function launchRecognition(): void {
        if (!editing.canEdit || !accrual.enabled) return;
        reviewMenuOpen = false;
        matchMenuOpen = false;
        accrual.openOverlay();
    }
    function launchMatches(): void {
        if (!editing.canEdit || !canOpenMatches) return;
        reviewMenuOpen = false;
        matchMenuOpen = false;
        matches.openRun();
    }

    // The toolbar's buttons, as the iOS app's menu: offered exactly
    // when the buttons are usable, with the badge counts in the labels.
    registerNativeActions(() => {
        if (!editing.canEdit) return [];
        const actions: NativeAction[] = [{id: "add-transaction", label: "Add transaction", icon: "plus", run: () => txnModal.openAdd()}];
        if (unknownCount > 0)
            actions.push({
                id: "review-unknowns",
                label: `Categorize (${unknownCount})`,
                icon: "questionmark.circle",
                run: () => launchReview("unknowns"),
            });
        if (recentCount > 0)
            actions.push({id: "review-recents", label: `Check new entries (${recentCount})`, icon: "checkmark.circle", run: () => launchReview("recents")});
        if (canOpenMatches)
            actions.push({id: "find-matches", label: matchCount > 0 ? `Find matches (${matchCount})` : "Find matches", icon: "link", run: launchMatches});
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
        actions.push({id: "reconcile", label: "Reconcile", icon: "checkmark.seal", run: () => void goto(reconcileHref())});
        // The Recognition overlay, only with the accrual helpers on.
        if (accrual.enabled)
            actions.push({
                id: "recognition",
                label: accrual.badgeCount > 0 ? `Recognition (${accrual.badgeCount})` : "Recognition",
                icon: "calendar",
                run: launchRecognition,
            });
        return actions;
    });

    /** Find match for one transaction: the cursored row, when it has an unlinked clearing posting. */
    const cursorFindable = (): boolean => {
        const txn = cursor.index === -1 ? null : slotFor(cursor.index).shows;
        return txn !== null && txn.transfer === undefined && txn.txn.csv === undefined && findableClearing(txn.txn).length > 0;
    };
    function findMatchAtCursor(): void {
        const txn = cursor.item;
        if (txn === null || !editing.canEdit || !cursorFindable()) return;
        matches.openFor(txn.index);
    }

    // Unlink and Forget rejection are confirmed in the TOOLBAR, as
    // a delete is: it cannot unmount mid-confirm, and it can say what goes.
    type ArmedMatch = {kind: "unlink"; row: JournalRow} | {kind: "forget"; txn: Transaction; value: string};
    let armedMatch = $state.raw<ArmedMatch | null>(null);
    let matchFailure = $state<string | null>(null);

    async function confirmMatch(): Promise<void> {
        const armed = armedMatch;
        if (armed === null) return;
        armedMatch = null;
        matchFailure = null;
        const result =
            armed.kind === "unlink"
                ? armed.row.transfer === undefined
                    ? null
                    : await matches.unlink(armed.row.transfer)
                : await matches.forget(armed.txn.index, armed.value);
        if (result !== null && !result.ok && result.failure.kind !== "conflict") matchFailure = result.failure.message;
    }

    // `enabled` rather than conditional registration, so the help sheet hides
    // these on a read-only engine AND the keys stay unclaimed there.
    const canEdit = (): boolean => editing.canEdit;

    /** The list's own keys stand down while the calendar shows: they would move a cursor nobody can see. */
    const inList = (): boolean => !calendar;
    /** Keys that act on the whole journal, not a row, work in both views. */
    const BOTH_VIEWS: ReadonlySet<string> = new Set(["n", "u", "r", "m", "a"]);

    registerKeys({
        id: "journal-table",
        priority: PRIORITY.widget,
        bindings: (
            [
                {
                    keys: "v",
                    label: "Switch between the list and the calendar",
                    group: "Journal",
                    enabled: () => calendarAllowed,
                    run: () => filters.setCalendar(!calendar),
                },
                {keys: "j", label: "Next transaction", group: "Journal", run: () => moveCursor(1)},
                {keys: "ArrowDown", label: "Next transaction", group: "Journal", run: () => moveCursor(1)},
                {keys: "k", label: "Previous transaction", group: "Journal", run: () => moveCursor(-1)},
                {keys: "ArrowUp", label: "Previous transaction", group: "Journal", run: () => moveCursor(-1)},
                // PageDown/PageUp are bound alongside the Ctrl chords deliberately:
                // Ctrl-U is view-source in Chrome and not reliably preventable, so
                // there has to be an uncontested path. Harmless in the WKWebView the
                // app ships in, real in `just dev`.
                {keys: "ctrl+d", label: "Half page down", group: "Journal", run: () => moveCursor(slotGeometry.halfPageSlots(cursor.index, 1, viewportHeight))},
                {
                    keys: "PageDown",
                    label: "Half page down",
                    group: "Journal",
                    run: () => moveCursor(slotGeometry.halfPageSlots(cursor.index, 1, viewportHeight)),
                },
                {keys: "ctrl+u", label: "Half page up", group: "Journal", run: () => moveCursor(-slotGeometry.halfPageSlots(cursor.index, -1, viewportHeight))},
                {keys: "PageUp", label: "Half page up", group: "Journal", run: () => moveCursor(-slotGeometry.halfPageSlots(cursor.index, -1, viewportHeight))},
                {keys: "g g", label: "First transaction", group: "Journal", run: () => (cursor.first(), reveal(cursor.index, "nearest"))},
                {keys: "G", label: "Last transaction", group: "Journal", run: () => (cursor.last(), reveal(cursor.index, "nearest"))},
                {
                    keys: "Escape",
                    label: "Clear the cursor",
                    group: "Journal",
                    run: () => (armedDelete !== null ? (armedDelete = null) : armedMatch !== null ? (armedMatch = null) : cursor.clear()),
                },
                {
                    keys: "Enter",
                    label: "Edit transaction",
                    group: "Journal",
                    enabled: canEdit,
                    run: () => {
                        if (cursor.item === null) return;
                        // A recognition group row stands for a month, not one transaction: Enter opens it.
                        const slot = slotFor(cursor.index);
                        if (slot.row !== null && standsForMonth(slot)) toggleGroupAt(slot.position, slot.row);
                        else openWhole(slot);
                    },
                },
                {keys: "e", label: "Edit description", group: "Journal", enabled: canEdit, run: () => quickEditCursor("description")},
                // A transaction showing its postings has no one category.
                {
                    keys: "c",
                    label: "Edit category (one-line rows)",
                    group: "Journal",
                    enabled: () => canEdit() && !slotExpanded(cursor.index),
                    run: () => quickEditCursor("category"),
                },
                {keys: "s", label: "Cycle status", group: "Journal", enabled: canEdit, run: () => void cycleStatus()},
                {keys: "x", label: "Delete transaction", group: "Journal", enabled: canEdit, run: armOrConfirmDelete},
                {keys: "n", label: "Add transaction", group: "Journal", enabled: canEdit, run: () => txnModal.openAdd()},
                {keys: "u", label: "Categorize", group: "Journal", enabled: () => canEdit() && unknownCount > 0, run: () => launchReview("unknowns")},
                {keys: "r", label: "Check new entries", group: "Journal", enabled: () => canEdit() && recentCount > 0, run: () => launchReview("recents")},
                {keys: "m", label: "Find matches", group: "Journal", enabled: () => canEdit() && canOpenMatches, run: launchMatches},
                // `a` for accruals — only with the helpers on.
                {keys: "a", label: "Recognition", group: "Journal", enabled: () => canEdit() && accrual.enabled, run: launchRecognition},
                {keys: "M", label: "Find a match for this transaction", group: "Journal", enabled: () => canEdit() && cursorFindable(), run: findMatchAtCursor},
                {
                    keys: "l",
                    label: "Show or hide a transaction's postings, a transfer's halves or a month of recognition entries",
                    group: "Journal",
                    enabled: () => {
                        if (cursor.index === -1) return false;
                        const slot = slotFor(cursor.index);
                        return (
                            slot.row?.transfer !== undefined ||
                            (slot.half === null && slot.row !== null && cursorMonth(slot.row) !== null) ||
                            togglableSlot(slot)
                        );
                    },
                    run: toggleCursorTransfer,
                },
                {
                    keys: "L",
                    label: "Group a transaction's postings by account",
                    group: "Journal",
                    enabled: () => {
                        if (cursor.index === -1) return false;
                        const slot = slotFor(cursor.index);
                        return togglableSlot(slot) && slot.row !== null && canGroup(slot.row.txn);
                    },
                    run: () => {
                        const slot = slotFor(cursor.index);
                        if (slot.row === null) return;
                        toggleGrouped(slot.position, slot.row);
                        reveal(cursor.index, "nearest");
                    },
                },
                {keys: "d", label: "Show every posting", group: "Journal", enabled: () => mode === "table", run: toggleDetail},
                // The cursored transaction, in the user's own editor. Not a
                // recognition group row: it stands for a month of entries.
                editorBinding("Journal", () => {
                    if (cursor.item === null) return null;
                    const slot = slotFor(cursor.index);
                    if (standsForMonth(slot)) return null;
                    return {transaction: cursor.item.index};
                }),
            ] satisfies Binding[]
        ).map((binding): Binding => {
            if (binding.keys === "v" || BOTH_VIEWS.has(binding.keys)) return binding;
            const enabled = binding.enabled;
            return {...binding, enabled: enabled === undefined ? inList : () => inList() && enabled()};
        }),
    });

    /** Keep the cursor in step with the mouse: clicking a row's button cursors that row. */
    function syncCursorFromTarget(target: EventTarget | null): void {
        const at = slotOfTarget(target);
        if (at !== null) cursor.to(at);
    }

    /** The display slot of the row `target` is in, or null outside the rows. */
    function slotOfTarget(target: EventTarget | null): number | null {
        const row = within(target, "[data-slot]");
        const at = row === null ? NaN : Number(row.getAttribute("data-slot"));
        return Number.isSafeInteger(at) ? at : null;
    }

    // EFFECT 1 — when the FILTER changes, jump back to the top: it is a
    // different list now, so the old scroll position means nothing.
    //
    // Keyed on `filters.value`, NOT on the rows. The rows are re-read after
    // every refresh — including the one an edit fires on success — so
    // keying on them sent the user back to row 0 after every inline edit. Nobody
    // noticed because clicking is slow; it becomes the first complaint the
    // moment a keystroke can cycle a status. `filters.value` is replaced
    // wholesale on every filter change, so its identity is a valid key.
    $effect(() => {
        void filters.value;
        void scroller;
        // On a phone the filter bar is above the list: only a page scrolled
        // past the list's top comes back to it.
        untrack(() => {
            if (!pageScroll) scrollListTo(0);
            else if (scrollTop > 0) scrollListTo(0);
        });
        cursor.clear();
        armedDelete = null;
        armedMatch = null;
        expanded = [];
        txnToggles = new Map();
    });

    // Problems-drawer navigation. Scroll a txn's row into (centered)
    // view and pulse it briefly so the eye lands on the right record.
    let pulseIndex = $state<number | null>(null);
    let pulseTimer: ReturnType<typeof setTimeout> | undefined;

    /**
     * Scroll to the transaction with tindex `index`, wherever it sits in the
     * filtered view. The client holds only the rows near the viewport, so the
     * engine says where it is (`/api/journal/position`); a transaction the
     * filter hides is not jumped to.
     */
    export async function scrollToTxn(index: number, how: "center" | "nearest" = "center"): Promise<void> {
        const found = await journalView.locate(index).catch(() => null);
        if (calendar) {
            // The calendar has no scroll to move: it turns to the transaction's
            // month instead, and pulses it there.
            if (found === null || found.date === null) return;
            if (monthOf(found.date) !== monthOf(filters.value.from ?? found.date)) filters.showMonth(monthOf(found.date));
            pulse(index);
            return;
        }
        const position = found === null || found.position === null ? null : layout.slotOf(found.position);
        if (position === null) return;
        reveal(position, how);
        // Arriving from the drawer leaves you on that row, so `j` continues from
        // there rather than starting over at the top.
        cursor.to(position);
        pulse(index);
    }

    function pulse(index: number): void {
        pulseIndex = index;
        clearTimeout(pulseTimer);
        pulseTimer = setTimeout(() => (pulseIndex = null), 2000);
    }

    // EFFECT 2 — re-reveal the cursor when the pitch changes.
    //
    // Pitch goes 40 → 104 across the card breakpoint, and doubles from 100 % to
    // 200 % interface scale, so the same `scrollTop` afterwards points at a
    // completely different row. That is a pre-existing bug the cursor happens
    // to make fixable: with a cursor there is finally a "here" to return to.
    $effect(() => {
        void pitch;
        untrack(resettleCursor);
    });

    // A new rows mode (`d`, the View menu, Settings) is a new way to read the
    // whole list: the `l` toggles made against the old one go, and the
    // groupings stay (still shown).
    let toggledUnder: RowsMode | null = null;
    $effect(() => {
        const requested = requestedRows;
        untrack(() => {
            if (toggledUnder !== null && toggledUnder !== requested && txnToggles.size > 0) {
                txnToggles = new Map([...txnToggles].filter(([, toggle]) => toggle.grouped).map(([position, toggle]) => [position, {...toggle, open: true}]));
            }
            toggledUnder = requested;
        });
    });

    // EFFECT 2b — keep the reader's place when the rows mode changes (`d`, the
    // View menu, a layout arriving). Every row's height moves at once, so the
    // same `scrollTop` would point somewhere else: the cursor keeps its place
    // on screen (then is brought fully into view), or, with no cursor, the
    // row at the top stays at the top.
    let drawnBy: {mode: RowsMode; geometry: LineGeometry} | null = null;
    $effect(() => {
        const next = {mode: rowsMode, geometry: slotGeometry};
        untrack(() => {
            const before = drawnBy;
            drawnBy = next;
            if (before === null || before.mode === next.mode || pageScroll || slotGeometry.layout.slots === 0) return;
            const anchor = cursor.index !== -1 ? cursor.index : before.geometry.slotAt(scrollTop);
            if (anchor < 0) return;
            const top = Math.max(0, next.geometry.offsetOf(anchor) - (before.geometry.offsetOf(anchor) - scrollTop));
            if (top !== scrollTop) scrollListTo(top);
            if (cursor.index !== -1) resettleCursor();
        });
    });

    // EFFECT 3 — consume focus requests from the problems store (declared AFTER
    // the two effects above so a drawer jump wins when they land in one flush).
    $effect(() => {
        const request = problems.focusRequest;
        if (request === null) return;
        void scrollToTxn(request.txnIndex);
        problems.clearFocus();
    });

    // EFFECT 4 — a review run closed: the cursor lands on the last transaction
    // it saved, so `j` carries on from there.
    $effect(() => {
        const request = reviewLaunch.returnTo;
        if (request === null) return;
        void scrollToTxn(request.txnIndex);
        reviewLaunch.clearReturn();
    });

    // EFFECT 5 — an undo brought an entry back, or put it as it was: the cursor
    // goes to it, so what changed is seen to change.
    $effect(() => {
        const request = lastChange.restored;
        if (request === null) return;
        lastChange.clearRestored();
        void scrollToTxn(request.txnIndex, "nearest");
    });

    // The review settings move the badges' counts: re-read the summary (not
    // on mount — the view's own load already asked with them).
    let reviewSettingsSeen = `${settings.reviewRecentLimit}:${settings.reviewMaxDays}`;
    $effect(() => {
        const seen = `${settings.reviewRecentLimit}:${settings.reviewMaxDays}`;
        if (seen === reviewSettingsSeen) return;
        reviewSettingsSeen = seen;
        untrack(() => journalView.refreshSummary());
    });
</script>

{#snippet confirmBar()}
    <!-- The delete confirm lives in the TOOLBAR, not in the row: this is
         outside the virtualized area so it cannot unmount mid-confirm, and
         unlike a row-local "Delete?" it can say WHAT is about to go. It also
         gives keyboard delete a mouse path for free — there was no delete
         affordance outside the transaction popup at all. Below `md` the
         toolbar may have scrolled away, so it floats at the bottom instead. -->
    {#if armedDelete !== null}
        <div class="flex items-center gap-2 rounded border border-error/40 px-2 py-1 text-sm" role="alert">
            <span>
                Delete <span class="font-mono">{armedDelete.date}</span>
                {armedDelete.description || "(no description)"}?
            </span>
            <button type="button" class="btn btn-error btn-xs" onclick={() => void confirmDelete()}>Delete</button>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (armedDelete = null)}>Keep</button>
        </div>
    {:else if armedMatch !== null}
        <div class="flex items-center gap-2 rounded border border-base-content/20 px-2 py-1 text-sm" role="alert" data-testid="match-confirm">
            {#if armedMatch.kind === "unlink"}
                {@const transfer = armedMatch.row.transfer}
                <span>
                    Unlink <span class="font-mono">{armedMatch.row.txn.date}</span>
                    {transfer?.from.label ?? "?"} → {transfer?.to.label ?? "?"}? Both halves stay; only their match tags go.
                </span>
                <button type="button" class="btn btn-warning btn-xs" onclick={() => void confirmMatch()} data-testid="match-confirm-go">Unlink</button>
            {:else}
                <span>Forget that {armedMatch.txn.description || "this transaction"} is not a match ({armedMatch.value})? It may be proposed again.</span>
                <button type="button" class="btn btn-warning btn-xs" onclick={() => void confirmMatch()} data-testid="match-confirm-go">Forget</button>
            {/if}
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (armedMatch = null)}>Keep</button>
        </div>
    {:else if matchFailure !== null}
        <div class="flex items-center gap-2 rounded border border-error/40 px-2 py-1 text-sm" role="alert" data-testid="match-failure">
            <span>Not saved: {matchFailure}</span>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => (matchFailure = null)}>Dismiss</button>
        </div>
    {/if}
{/snippet}

{#snippet row(slot: Slot, shows: JournalRow, mode: "row" | "card")}
    {#if slot.half === null && shows.recognitionGroup !== undefined && pinned === null}
        <RecognitionGroupRow
            group={shows.recognitionGroup}
            txn={shows.txn}
            {columns}
            {mode}
            cursor={cursor.index === slot.at}
            {pinned}
            at={slot.at}
            {debitCredit}
            registerOf={registerFor(slot)}
            onToggle={() => {
                cursor.to(slot.at);
                toggleGroupAt(slot.position, shows);
            }}
        />
    {:else}
        {@render txnRow(slot, shows, mode)}
    {/if}
{/snippet}

{#snippet txnRow(slot: Slot, shows: JournalRow, mode: "row" | "card")}
    <TransactionRow
        txn={shows.txn}
        {columns}
        {mode}
        flags={shows.flags}
        pulse={pulseIndex === shows.txn.index}
        cursor={cursor.index === slot.at}
        marker={markerOf(shows)}
        {pinned}
        running={shows.running ?? null}
        at={slot.at}
        reconciled={shows.reconciled === true}
        transfer={slot.half === null ? shows.transfer : undefined}
        expanded={openPositions.includes(slot.position)}
        nested={isNested(slot)}
        linked={slot.half !== null || shows.linked === true}
        onToggle={() => toggleTransfer(slot.position)}
        onUnlink={() => ((armedDelete = null), (armedMatch = {kind: "unlink", row: shows}))}
        onForget={(value) => ((armedDelete = null), (armedMatch = {kind: "forget", txn: shows.txn, value}))}
        onFindMatch={() => matches.openFor(shows.txn.index)}
        swipe={mode === "card" && editing.canEdit && shows.txn.csv === undefined ? swipeFor(shows) : null}
        onDetail={mode === "card" || shows.txn.csv !== undefined ? () => openDetail(shows) : undefined}
        lines={mode === "row" ? layout.linesOf(slot.at) : 0}
        {amountsStyle}
        registerOf={registerFor(slot)}
        grouped={slot.half === null && toggleAt(slot.position, slot.row)?.grouped === true}
        band={mode === "row" && rowsMode !== "compact" ? slot.position % 2 === 1 : null}
        onGroup={mode === "row" && togglableSlot(slot)
            ? () => {
                  cursor.to(slot.at);
                  if (slot.row !== null) toggleGrouped(slot.position, slot.row);
              }
            : undefined}
    />
{/snippet}

<!-- From `md` the list starts from nothing (`basis-0`) and grows into what its
     frame has (routes/+page.svelte), never below 16rem: on a window short in rem
     (a big interface scale, a small screen) the page scrolls, rather than the
     table squeezing to nothing and its toolbar spilling under the totals. -->
<!-- The calendar's weeks are a fixed height, so in it the section is as tall as
     its content (the page scrolls) rather than a share of the window. -->
<section
    bind:this={section}
    class={["flex grow flex-col", calendar ? "shrink-0" : "min-h-40 md:min-h-64 md:basis-0"]}
    bind:clientWidth={null, (width) => (sectionWidth = width ?? null)}
>
    {#if pageScroll}
        <!-- Below `md`: Add, one Review menu and the column menu on
             one line (wrapping at a big interface scale). The menu holds the
             three review launchers with their counts and both groups'
             settings: three buttons in a row left room for two letters of
             each label. No tooltips: nothing hovers on a phone. The menu's
             panel hangs from the whole row (`static` details in a `relative`
             row), at its right edge and never wider than it, wherever the button wrapped to. -->
        <div class="flex flex-col gap-2 pb-1" data-testid="journal-toolbar-narrow">
            <div class="relative flex flex-wrap items-center justify-between gap-2">
                {#if editing.canEdit}
                    <button type="button" class="btn gap-1 btn-primary btn-sm" onclick={() => txnModal.openAdd()}>
                        <span class="text-base leading-none">+</span> Add transaction
                    </button>
                {:else}
                    <span></span>
                {/if}
                <div class="ml-auto flex flex-wrap items-center justify-end gap-1">
                    {#if editing.canEdit}
                        <details
                            class="dropdown static dropdown-end"
                            bind:open={reviewMenuOpen}
                            use:dismissible={{active: reviewMenuOpen, outside: true, onDismiss: () => (reviewMenuOpen = false)}}
                        >
                            <summary class="{REVIEW_BUTTON} gap-1.5" aria-label="Review ({reviewTotal} to look at)" data-testid="review-menu-button">
                                Review
                                <span
                                    class={["badge badge-sm tabular-nums", unknownCount > 0 ? "badge-warning" : matchCount > 0 ? "badge-info" : "badge-ghost"]}
                                    data-testid="review-menu-count"
                                >
                                    {reviewTotal}
                                </span>
                                <ReviewIcon name="chevron-down" class="h-3.5 w-3.5" />
                            </summary>
                            <div
                                class="dropdown-content z-20 mt-1 max-h-[70dvh] w-[min(24rem,100%)] overflow-x-hidden overflow-y-auto overscroll-contain rounded-box border border-base-300 bg-base-200 p-2 shadow-lg"
                                data-testid="review-menu"
                            >
                                <ul class="menu w-full p-0 text-base">
                                    <li class={[unknownCount === 0 && "menu-disabled"]}>
                                        <button
                                            type="button"
                                            class="justify-between"
                                            disabled={unknownCount === 0}
                                            onclick={() => launchReview("unknowns")}
                                            data-testid="review-unknowns-button"
                                        >
                                            Categorize
                                            <span
                                                class={["badge badge-sm tabular-nums", unknownCount > 0 ? "badge-warning" : "badge-ghost"]}
                                                data-testid="review-unknowns-count"
                                            >
                                                {unknownCount}
                                            </span>
                                        </button>
                                    </li>
                                    <li class={[recentCount === 0 && "menu-disabled"]}>
                                        <button
                                            type="button"
                                            class="justify-between"
                                            disabled={recentCount === 0}
                                            onclick={() => launchReview("recents")}
                                            data-testid="review-recents-button"
                                        >
                                            Check new entries
                                            <span class="badge badge-ghost badge-sm tabular-nums" data-testid="review-recents-count">{recentCount}</span>
                                        </button>
                                    </li>
                                    <li class={[!canOpenMatches && "menu-disabled"]}>
                                        <button
                                            type="button"
                                            class="justify-between"
                                            disabled={!canOpenMatches}
                                            onclick={launchMatches}
                                            data-testid="find-matches-button"
                                        >
                                            Find matches
                                            <span
                                                class={["badge badge-sm tabular-nums", matchCount > 0 ? "badge-info" : "badge-ghost"]}
                                                data-testid="find-matches-count"
                                            >
                                                {matchCount}
                                            </span>
                                        </button>
                                    </li>
                                    <li>
                                        <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
                                        <a href={reconcileHref()} data-testid="reconcile-link">Reconcile</a>
                                    </li>
                                    {#if accrual.enabled}
                                        <li>
                                            <button type="button" class="justify-between" onclick={launchRecognition} data-testid="recognition-menu-button">
                                                Recognition
                                                <span
                                                    class={["badge badge-sm tabular-nums", accrual.badgeCount > 0 ? "badge-info" : "badge-ghost"]}
                                                    title={accrual.badgeBreakdown}
                                                    data-testid="recognition-menu-count"
                                                >
                                                    {accrual.badgeCount}
                                                </span>
                                            </button>
                                        </li>
                                    {/if}
                                </ul>
                                <div class="mt-2 border-t border-base-content/10 px-1 pt-2">
                                    <ReviewSettings />
                                    {#if olderCount > 0 && settings.matchLookback !== 0}
                                        <p class="mt-2 text-xs text-muted" data-testid="find-matches-older">{olderLabel(olderCount)}</p>
                                    {/if}
                                    {#if noClearing}
                                        <p class="mt-2 text-xs text-muted">
                                            {matchTip}
                                            <a class="link" href={MATCHING_DOCS} target="_blank" rel="noopener noreferrer" data-testid="find-matches-docs">
                                                How?
                                            </a>
                                        </p>
                                    {/if}
                                </div>
                            </div>
                        </details>
                    {/if}
                    {#if !calendar}
                        <ColumnMenu cards={mode === "card"} />
                    {/if}
                </div>
            </div>
            {#if armedDelete !== null || armedMatch !== null || matchFailure !== null}
                <div class="fixed inset-x-3 bottom-[calc(0.75rem+var(--ll-bottom-inset))] z-30 rounded-box bg-base-100 shadow-lg [&>div]:flex-wrap">
                    {@render confirmBar()}
                </div>
            {/if}
        </div>
    {:else}
        <!-- Wraps rather than overflowing when a big interface scale leaves too few rem across. -->
        <div class="flex flex-wrap items-center justify-between gap-2 pb-1">
            {#if editing.canEdit}
                <div class="flex flex-wrap items-center gap-2">
                    <button type="button" class="btn gap-1 btn-primary btn-sm" onclick={() => txnModal.openAdd()}>
                        <span class="text-base leading-none">+</span> Add transaction
                    </button>
                    <!-- Review: a count badge on each, disabled at zero. -->
                    <span
                        class="tooltip tooltip-bottom"
                        data-tip={unknownCount === 0 ? "No uncategorised transactions in the review window" : hint("Categorize", "u")}
                    >
                        <button
                            type="button"
                            class="{REVIEW_BUTTON} gap-1.5"
                            disabled={unknownCount === 0}
                            onclick={() => launchReview("unknowns")}
                            data-testid="review-unknowns-button"
                        >
                            Categorize
                            <span
                                class={["badge badge-sm tabular-nums", unknownCount > 0 ? "badge-warning" : "badge-ghost"]}
                                data-testid="review-unknowns-count"
                            >
                                {unknownCount}
                            </span>
                        </button>
                    </span>
                    <div class="flex">
                        <span
                            class="tooltip tooltip-bottom"
                            data-tip={recentCount === 0 ? "Nothing unreviewed in the review window" : hint("Check new entries", "r")}
                        >
                            <button
                                type="button"
                                class="{REVIEW_BUTTON} gap-1.5 rounded-r-none"
                                disabled={recentCount === 0}
                                onclick={() => launchReview("recents")}
                                data-testid="review-recents-button"
                            >
                                Check new entries
                                <span class="badge badge-ghost badge-sm tabular-nums" data-testid="review-recents-count">{recentCount}</span>
                            </button>
                        </span>
                        <!-- End-aligned: a left-aligned panel ran past the window whenever the toolbar wrapped (daisyUI's sm: is a media query, so it never tracked that). -->
                        <details
                            class="dropdown dropdown-end"
                            bind:open={reviewMenuOpen}
                            use:dismissible={{active: reviewMenuOpen, outside: true, onDismiss: () => (reviewMenuOpen = false)}}
                        >
                            <summary
                                class="{REVIEW_BUTTON} rounded-l-none border-l-base-content/20 px-1.5"
                                aria-label="Review settings"
                                title="Review settings"
                            >
                                <ReviewIcon name="chevron-down" class="h-3.5 w-3.5" />
                            </summary>
                            <div class="dropdown-content z-20 mt-1 rounded-box border border-base-300 bg-base-200 p-3 shadow-lg">
                                <ReviewSettings />
                            </div>
                        </details>
                    </div>
                    <!-- Find Matches: disabled with nothing to propose, and,
                         with no clearing account declared, says how to declare one.
                         Its ▾ holds the window and the lookback, as
                         Check new entries' holds the review settings. -->
                    <div class="flex">
                        <span class="tooltip tooltip-bottom before:max-w-72 before:whitespace-normal" data-tip={matchTip}>
                            <button
                                type="button"
                                class="{REVIEW_BUTTON} gap-1.5 rounded-r-none"
                                disabled={!canOpenMatches}
                                onclick={launchMatches}
                                data-testid="find-matches-button"
                            >
                                <ReviewIcon name="link" class="h-3.5 w-3.5" />
                                Find Matches
                                <span class={["badge badge-sm tabular-nums", matchCount > 0 ? "badge-info" : "badge-ghost"]} data-testid="find-matches-count">
                                    {matchCount}
                                </span>
                            </button>
                        </span>
                        <!-- End-aligned: a left-aligned panel ran past the window whenever the toolbar wrapped (daisyUI's sm: is a media query, so it never tracked that). -->
                        <details
                            class="dropdown dropdown-end"
                            bind:open={matchMenuOpen}
                            use:dismissible={{active: matchMenuOpen, outside: true, onDismiss: () => (matchMenuOpen = false)}}
                        >
                            <summary
                                class="{REVIEW_BUTTON} rounded-l-none border-l-base-content/20 px-1.5"
                                aria-label="Find Matches settings"
                                title="Find Matches settings"
                                data-testid="find-matches-menu"
                            >
                                <ReviewIcon name="chevron-down" class="h-3.5 w-3.5" />
                            </summary>
                            <div class="dropdown-content z-20 mt-1 rounded-box border border-base-300 bg-base-200 p-3 shadow-lg">
                                <ReviewSettings show="matches" />
                                {#if olderCount > 0 && settings.matchLookback !== 0}
                                    <p class="mt-2 text-xs text-muted" data-testid="find-matches-older">{olderLabel(olderCount)}</p>
                                {/if}
                            </div>
                        </details>
                    </div>
                    {#if noClearing}
                        <a
                            class="link text-xs text-muted link-hover"
                            href={MATCHING_DOCS}
                            target="_blank"
                            rel="noopener noreferrer"
                            data-testid="find-matches-docs"
                        >
                            How?
                        </a>
                    {/if}
                    <span class="tooltip tooltip-bottom" data-tip={hint("Check an account against its statement", "g c")}>
                        <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query -->
                        <a class={REVIEW_BUTTON} href={reconcileHref()} data-testid="reconcile-link">Reconcile</a>
                    </span>
                    <!-- Recognition, beside Find Matches. Renders nothing with the helpers off. -->
                    <RecognitionButton onOpen={launchRecognition} />
                </div>
            {:else}
                <span></span>
            {/if}
            {@render confirmBar()}
            <!-- `ml-auto`: on a line of its own (a wrapped toolbar) it stays on the right, where its menu opens leftwards. -->
            <div class="ml-auto flex items-center gap-1">
                {#if !calendar}
                    <ColumnMenu cards={mode === "card"} />
                {/if}
                <!-- The view toggle sits last, so hiding the column menu in the calendar does not move it. -->
                {#if calendarAllowed}
                    <div class="join" role="group" aria-label="Journal view">
                        <button
                            type="button"
                            class={["btn join-item btn-ghost btn-xs", !calendar && "btn-active"]}
                            aria-pressed={!calendar}
                            aria-label="List view"
                            title={hint("List view", "v")}
                            onclick={() => filters.setCalendar(false)}
                            data-testid="view-list"
                        >
                            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor" class="h-4 w-4" aria-hidden="true">
                                <path
                                    fill-rule="evenodd"
                                    d="M2 3.75A.75.75 0 0 1 2.75 3h10.5a.75.75 0 0 1 0 1.5H2.75A.75.75 0 0 1 2 3.75ZM2 8a.75.75 0 0 1 .75-.75h10.5a.75.75 0 0 1 0 1.5H2.75A.75.75 0 0 1 2 8Zm0 4.25a.75.75 0 0 1 .75-.75h10.5a.75.75 0 0 1 0 1.5H2.75a.75.75 0 0 1-.75-.75Z"
                                    clip-rule="evenodd"
                                />
                            </svg>
                        </button>
                        <button
                            type="button"
                            class={["btn join-item btn-ghost btn-xs", calendar && "btn-active"]}
                            aria-pressed={calendar}
                            aria-label="Calendar view"
                            title={hint("Calendar view", "v")}
                            onclick={() => filters.setCalendar(true)}
                            data-testid="view-calendar"
                        >
                            <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor" class="h-4 w-4" aria-hidden="true">
                                <path
                                    fill-rule="evenodd"
                                    d="M4 1.75a.75.75 0 0 1 1.5 0V3h5V1.75a.75.75 0 0 1 1.5 0V3a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2V1.75ZM4.5 6a1 1 0 0 0-1 1v4.5a1 1 0 0 0 1 1h7a1 1 0 0 0 1-1V7a1 1 0 0 0-1-1h-7Z"
                                    clip-rule="evenodd"
                                />
                            </svg>
                        </button>
                    </div>
                {/if}
            </div>
        </div>
    {/if}
    <!-- There is no DOM focus on the cursored row (see the cursor's comment), so
         nothing would otherwise be announced as it moves. -->
    <div class="sr-only" aria-live="polite" aria-atomic="true">{announcement}</div>
    <!-- What `d`, `l` and `L` just changed. -->
    <div class="sr-only" aria-live="polite" aria-atomic="true" data-testid="journal-notice">{notice}</div>
    {#if calendar}
        <CalendarView pulse={pulseIndex} />
    {:else}
        {#if mode === "card" && columns.accounts && registerOf !== null}
            <!-- Cards have no heading to say it. -->
            <p class="pb-1 text-xs [overflow-wrap:anywhere] text-muted" data-testid="register-note">Showing the accounts other than {registerOf}</p>
        {/if}
        <!-- From `md` the list is its own scroller and fills the section; until
             the page has brought it into place (`inPlace`) it leaves scrolling to
             the page, its scrollbar's room kept so the columns hold still. Below `md` the page scrolls (routes/+page.svelte) and the
             list is simply as tall as its rows: the window comes from the page's
             scroll (the effect above), not from this box. -->
        <div
            bind:this={scroller}
            bind:clientHeight={
                null,
                (height) => {
                    if (!pageScroll && typeof height === "number") viewportHeight = height;
                }
            }
            bind:clientWidth={containerWidth}
            onscroll={(event) => (scrollTop = event.currentTarget.scrollTop)}
            onfocusin={(event) => syncCursorFromTarget(event.target)}
            {@attach listenToRows}
            data-journal-list
            class={pageScroll
                ? "rounded-lg border border-base-300"
                : [
                      "h-[calc(100dvh-9rem-var(--ll-chrome-top))] min-h-64 grow rounded-lg border border-base-300 md:h-auto md:min-h-0",
                      inPlace ? "overflow-y-auto" : "[scrollbar-gutter:stable] overflow-y-hidden",
                  ]}
        >
            {#if journalView.rowsError !== null}
                <!-- A failed rows request never answers: without this the
                     spinner (or the skeleton rows) would wait for good. -->
                <div class="flex justify-center p-4" data-testid="journal-rows-error">
                    <div class="alert flex max-w-xl flex-col items-start gap-2 rounded-box px-4 py-3 text-sm alert-error" role="alert">
                        <!-- A refusal (a search the engine can't read) gets
                             the same answer every time: no Retry. -->
                        <span class="font-semibold">
                            {journalView.rowsRefused ? "Ledgeline can't show these transactions." : "Couldn't load these transactions."}
                        </span>
                        <span class="break-words">{journalView.rowsError}</span>
                        {#if !journalView.rowsRefused}
                            <button type="button" class="btn btn-sm" onclick={() => journalView.retry()}>Retry</button>
                        {/if}
                    </div>
                </div>
            {/if}
            {#if journalView.total === null}
                {#if journalView.rowsError === null}
                    <div class="flex justify-center p-8" aria-label="Loading transactions"><span class="loading loading-spinner"></span></div>
                {/if}
            {:else if total === 0}
                {#if filters.value.from !== null || filters.value.to !== null}
                    <!-- The usual reason a search finds nothing is the date
                         range: one click widens it, keeping everything else. -->
                    <div class="flex flex-col items-center gap-3 p-8 text-center text-sm text-muted" data-testid="journal-empty">
                        <span>No transactions match in this date range.</span>
                        <button type="button" class="btn btn-sm" onclick={() => filters.applyPreset("all")}>Search all time</button>
                    </div>
                {:else}
                    <div class="p-8 text-center text-sm text-muted" data-testid="journal-empty">No transactions match the current filters.</div>
                {/if}
            {:else if mode === "table"}
                <table class="table table-fixed table-sm">
                    <colgroup>
                        {#if columns.date}<col class="w-24" />{/if}
                        {#if columns.status}<col class="w-16" />{/if}
                        {#if columns.description}<col />{/if}
                        {#if columns.accounts}<col />{/if}
                        {#if columns.amount}
                            {#if debitCredit}<col class="w-28 lg:w-32" /><col class="w-28 lg:w-32" />{:else}<col class="w-36" />{/if}
                        {/if}
                        {#if pinned !== null}<col class="w-32" /><col class="w-44" />{/if}
                    </colgroup>
                    <thead class="sticky top-0 z-10 bg-base-200" style:top={pageScroll ? "var(--ll-chrome-top)" : undefined} bind:clientHeight={headHeight}>
                        <tr class="text-muted">
                            {#if columns.date}<th class="text-left">Date</th>{/if}
                            {#if columns.status}<th class="text-left">Status</th>{/if}
                            {#if columns.description}<th class="text-left">Description</th>{/if}
                            <!-- One measurement for the whole column: `table-fixed`
                             makes every accounts cell this wide, so the chips
                             below fit themselves to real pixels without a
                             ResizeObserver per row. -->
                            {#if columns.accounts}
                                <th
                                    class="text-left"
                                    title={registerOf === null
                                        ? undefined
                                        : `Every transaction here is in ${registerOf}, so a line with an arrow leaves it out`}
                                    use:measureAccountColumn
                                    data-testid="accounts-header"
                                >
                                    {registerOf === null ? "Accounts" : "Other accounts"}
                                </th>
                            {/if}
                            {#if columns.amount}
                                {#if debitCredit}
                                    <!-- "Dr"/"Cr" below `lg`, where the columns are narrower. -->
                                    <th class="text-right" aria-label="Debit" title="Debit: positive amounts" data-testid="debit-header">
                                        <span class="lg:hidden" aria-hidden="true">Dr</span><span class="hidden lg:inline" aria-hidden="true">Debit</span>
                                    </th>
                                    <th class="text-right" aria-label="Credit" title="Credit: negative amounts, shown unsigned" data-testid="credit-header">
                                        <span class="lg:hidden" aria-hidden="true">Cr</span><span class="hidden lg:inline" aria-hidden="true">Credit</span>
                                    </th>
                                {:else}
                                    <th
                                        class="text-right"
                                        title={amountsFallback
                                            ? "Amounts are signed here: Debit and Credit do not fit beside a running balance at this width"
                                            : undefined}
                                        data-testid="amount-header"
                                    >
                                        Amount
                                    </th>
                                {/if}
                            {/if}
                            {#if pinned !== null}
                                <th class="text-right" title="What the row did to {pinned}">Change</th>
                                <th
                                    class="text-right"
                                    title={journalView.query?.filter.query
                                        ? `${pinned}'s balance after the row, counting matching transactions only`
                                        : `${pinned}'s balance after the row, over the whole journal`}
                                    data-testid="running-balance-header"
                                >
                                    Balance
                                </th>
                            {/if}
                        </tr>
                    </thead>
                    <tbody>
                        {#if win.padTop > 0}
                            <tr aria-hidden="true" style="height: {win.padTop}px"><td colspan={colCount} class="p-0"></td></tr>
                        {/if}
                        {#each visible as slot (slotKey(slot))}
                            {#if slot.shows === null}
                                <!-- A row whose block is still loading: same height, no
                                 `data-txn` (nothing to act on), hidden from AT. -->
                                <tr
                                    class="h-10"
                                    style:height={layout.linesOf(slot.at) > 0 ? `${slotGeometry.heightOf(slot.at)}px` : undefined}
                                    aria-hidden="true"
                                    data-skeleton
                                >
                                    <td colspan={colCount} class="py-1"><div class="h-3 w-full skeleton opacity-40"></div></td>
                                </tr>
                            {:else}
                                {@render row(slot, slot.shows, "row")}
                            {/if}
                        {/each}
                        {#if win.padBottom > 0}
                            <tr aria-hidden="true" style="height: {win.padBottom}px"><td colspan={colCount} class="p-0"></td></tr>
                        {/if}
                    </tbody>
                </table>
            {:else}
                <div class="p-2" style="padding-top: {win.padTop + topInset}px; padding-bottom: {win.padBottom + topInset}px">
                    {#each visible as slot (slotKey(slot))}
                        {#if slot.shows === null}
                            <div class="mb-2 h-20 skeleton opacity-40" aria-hidden="true" data-skeleton></div>
                        {:else}
                            {@render row(slot, slot.shows, "card")}
                        {/if}
                    {/each}
                </div>
            {/if}
        </div>
    {/if}
    {#if rowMenu !== null}
        <!-- The detail sheet of a card, or of an entry made from CSV data: the whole transaction, read-only,
             then everything the row offers a mouse and a keyboard. -->
        <TxnDetailSheet
            txn={rowMenu.txn}
            reconciled={rowMenu.reconciled === true}
            note={transferNote(rowMenu)}
            actions={detailActions(rowMenu)}
            onClose={closeRowMenu}
        />
    {/if}
</section>
