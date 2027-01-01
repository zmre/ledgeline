<script lang="ts">
    // One transaction: a fixed-height table row on desktop, a compact
    // card at narrow widths. Renders only the columns enabled in settings.
    // `flags` (background-check problems for this txn) render as a
    // severity dot with a tooltip; `pulse` briefly highlights the row after
    // problems-drawer navigation.
    //
    // Editing (native engine only): clicking the description or an account opens
    // both as fields in the row, with a strip of buttons under it (quickEdit.ts
    // keeps what is typed and saves it). The selected row carries "Edit
    // details", which opens the whole transaction. The table hears the clicks
    // and keys that are not a control's own.
    //
    // Transfers: a collapsed linked pair (`transfer`) shows its
    // anchoring half's own description followed by ⇄, "→ Jan 2" when the
    // other half is dated differently, and the two real accounts in the
    // ordinary account cell (read-only); ▸ (in the gutter) expands it — the
    // table owns that state — and a hover button unlinks it. Its two halves
    // render under it as ordinary, tinted rows (`nested`). A row whose postings carry a `nomatch` rejection
    // shows a small ≠ that offers Forget rejection. A row with an unlinked
    // clearing posting offers Find match among its hover actions.
    //
    // Posting lines: when the table's geometry gives this slot
    // `lines` > 0, the row is drawn EXPANDED: a header row (date, status, the
    // code before the description, `=date2` and tags muted under Accounts, no
    // amount) and then one PostingLine row per posting amount,
    // sibling `<tr>`s in the same `<tbody>` as a transfer's halves are. The
    // count is the engine's: more rows end in `+N more`, fewer are
    // padded, so the band is exactly the height the window was laid out
    // with. `lines` = 0 draws today's one-line row unchanged.
    import {textMeasurer} from "#lib/components/textWidth.js";
    import {uniformAccountLabels} from "#lib/domain/accounts.js";
    import {styleOf} from "#lib/format/amounts.js";
    import type {JournalAmounts} from "#lib/settings/uiPrefs.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {rootPx} from "#ui/theme/scale.js";
    import {accountColumn} from "./accountColumn.svelte";
    import {canGroup, clipLegRows, legHeader, transactionLegs, transferLegLines, type LegOptions, type PostingLine as Leg} from "./legs";
    import PostingLine from "./PostingLine.svelte";
    import {hint} from "#ui/keys/hint.svelte.js";
    import {maxSeverity, type Problem} from "#lib/checks/engine.js";
    import type {Transaction} from "#lib/domain/types.js";
    import type {RunningCell, TransferRow} from "#lib/journalView/types.js";
    import {findableClearing, rejectionsOf} from "#lib/matching/model.js";
    import {editing} from "#lib/stores/editing.svelte.js";
    import type {ColumnConfig} from "#lib/stores/settings.svelte.js";
    import {rowShadow, shortDate, stripeColor, type RowMarker} from "#lib/review/card.js";
    import ReviewIcon from "#lib/review/ui/ReviewIcon.svelte";
    import AccountsCell from "./AccountsCell.svelte";
    import AmountCell from "./AmountCell.svelte";
    import CommentIndicator from "./CommentIndicator.svelte";
    import RunningCells from "./RunningCells.svelte";
    import StatusBadge from "./StatusBadge.svelte";
    import StatusCell from "./StatusCell.svelte";
    import SwipeCard from "#ui/components/swipe/SwipeCard.svelte";
    import type {SwipeAction} from "#ui/components/swipe/swipe.js";
    import {txnModal} from "./edit/modalState.svelte";
    import {untrack} from "svelte";
    import AccountInput from "#ui/components/AccountInput.svelte";
    import {TYPING_ATTRIBUTE} from "#ui/ui/typing.js";
    import {quickEdit, quickFields, type QuickField} from "./quickEdit.svelte";
    import {formatAmount} from "#lib/domain/money.js";
    import {localToday} from "#lib/stores/filters.svelte.js";
    import {accountFlow, accountsText, cardDate, csvNote, generatedPostings, isStatementEntry, transferFlow, txnFlowAmounts} from "./rowModel";

    let {
        txn,
        columns,
        mode = "row",
        flags = [],
        pulse = false,
        cursor = false,
        marker = null,
        pinned = null,
        running = null,
        reconciled = false,
        at,
        transfer,
        expanded = false,
        nested = false,
        linked = false,
        onToggle,
        onUnlink,
        onForget,
        onFindMatch,
        swipe = null,
        onDetail,
        lines = 0,
        amountsStyle = "signed",
        grouped = false,
        band = null,
        onGroup,
        registerOf = null,
    }: {
        txn: Transaction;
        columns: ColumnConfig;
        mode?: "row" | "card";
        flags?: Problem[];
        pulse?: boolean;
        cursor?: boolean;
        /** The review stripe: unknown, unreviewed-in-window, or none. */
        marker?: RowMarker;
        /** The pinned running balance's account: adds the Change and Balance columns. */
        pinned?: string | null;
        /** This row's running-balance cell, while `pinned` is set. */
        running?: RunningCell | null;
        /** On a statement that agreed with the books: the green circle. */
        reconciled?: boolean;
        /** The table's display slot, so a click can put the cursor on THIS row (a half shares its index with its transfer row). */
        at?: number;
        /** This row is a collapsed linked pair, `txn` its anchoring half. */
        transfer?: TransferRow;
        /** The transfer row is expanded: its halves show under it. */
        expanded?: boolean;
        /** One half of an expanded transfer row, shown under it. */
        nested?: boolean;
        /** The ⇄ icon: the transaction is in a link but is not collapsed (a half, or a transaction in two links). */
        linked?: boolean;
        onToggle?: () => void;
        onUnlink?: () => void;
        /** Forget rejection: the `nomatch` value to remove. */
        onForget?: (value: string) => void;
        /** Find match: open the matcher on this transaction. Offered when it has an unlinked clearing posting. */
        onFindMatch?: () => void;
        /** A card's touch gestures: swipe right, the actions a swipe left reveals, and a long press (Edit). */
        swipe?: {leading: SwipeAction | null; trailing: SwipeAction[]; onLongPress: () => void} | null;
        /** Open the read-only detail sheet: a card's tap (without it a tap edits), and the `csv` badge. */
        onDetail?: () => void;
        /** Posting-line rows the table's geometry gives this slot; 0 draws the one-line row. Row mode only. */
        lines?: number;
        /** Signed amounts, or Debit and Credit columns: the table then has two amount columns. */
        amountsStyle?: JournalAmounts;
        /** One posting line per account (`L`). */
        grouped?: boolean;
        /** Auto and detail modes: true for the alternate band's faint background, false for the other; null (compact mode) for no banding. */
        band?: boolean | null;
        /** Toggle group by account: the header's hover button, offered when an account repeats. */
        onGroup?: () => void;
        /** The one account the list is a register of, which the row's accounts leave out. Its posting lines and its sheet have every posting. */
        registerOf?: string | null;
    } = $props();

    /** The posting lines' text size (`text-xs`), for measuring account names against the column. */
    const LINE_TEXT_REM = 0.75;
    /** A posting line's indent (`pl-4`). */
    const INDENT_REM = 1;
    /** The `auto` badge beside a generated posting's account, with its gap. */
    const AUTO_BADGE_REM = 2.5;

    const expandedRow = $derived(mode === "row" && lines > 0);
    const debitCredit = $derived(amountsStyle === "debitCredit");
    /** The columns this row spans: the shown ones, Debit and Credit as two, and a pinned balance's Change and Balance. */
    const colCount = $derived(Object.values(columns).filter(Boolean).length + (debitCredit && columns.amount ? 1 : 0) + (pinned === null ? 0 : 2));
    const legHead = $derived(expandedRow ? legHeader(txn) : null);
    const legLines = $derived.by((): readonly Leg[] => {
        if (!expandedRow) return [];
        const styles = journal.reportStyles;
        const options: LegOptions = {amounts: amountsStyle, grouped, styleOf: (commodity) => styleOf(styles, commodity)};
        const pair = transfer;
        if (pair === undefined) return transactionLegs(txn, options).lines;
        // A collapsed transfer shows its two real legs, each from the half that holds it.
        const halfTxn = (index: number): Transaction | undefined => pair.halves.find((half) => half.txn.index === index)?.txn;
        const ends = [pair.from, pair.to].flatMap((end) => {
            const holder = halfTxn(end.index);
            return holder === undefined ? [] : [{txn: holder, account: end.account}];
        });
        return transferLegLines(ends, options);
    });
    const clipped = $derived(clipLegRows(legLines, lines));
    /**
     * Every posting line of the transaction at ONE abbreviation depth, the
     * one its longest name needs in the measured Accounts column, less the
     * indent and whatever is drawn beside a name. Full names when nothing has
     * measured the column (the first frame, jsdom): CSS clips them from the left.
     */
    const accountLabels = $derived.by((): ReadonlyMap<string, string> => {
        const names = [...new Set(legLines.map((line) => line.account))];
        const root = rootPx();
        const measure = textMeasurer(LINE_TEXT_REM * root);
        if (measure === null || accountColumn.width <= 0) return new Map(names.map((name) => [name, name]));
        let room = accountColumn.width - INDENT_REM * root;
        if (legLines.some((line) => line.virtual !== "regular")) room -= measure("()");
        if (legLines.some((line) => line.generated !== null)) room -= AUTO_BADGE_REM * root;
        if (pinned !== null) room -= measure("▸ ");
        const labels = uniformAccountLabels(names, Math.max(0, room), measure);
        return new Map(names.map((name, i) => [name, labels[i]]));
    });
    const groupable = $derived(expandedRow && transfer === undefined && onGroup !== undefined && canGroup(txn));
    /** The band's last drawn row keeps the table's hairline under it; everything above it in the band drops its own. */
    /** Keys for the empty rows that pad a band to the engine's count. */
    const fillerRows = $derived(Array.from({length: clipped.filler}, (_, i) => i));
    const bandRows = $derived(clipped.rows.length + (clipped.more > 0 ? 1 : 0) + clipped.filler);

    /** The other half of a transfer row, for "→ Jan 2". */
    const partner = $derived(transfer?.halves.find((half) => half.txn.index !== txn.index)?.txn ?? null);
    /** The transfer's two real accounts, source first, shown like any row's accounts. */
    const ends = $derived.by((): readonly [string, string] | null => {
        const from = transfer?.from.account;
        const to = transfer?.to.account;
        return from === undefined || from === null || to === undefined || to === null ? null : [from, to];
    });
    const rejections = $derived(transfer === undefined ? rejectionsOf(txn) : []);
    const findable = $derived(transfer === undefined && onFindMatch !== undefined && findableClearing(txn).length > 0);

    const amounts = $derived(txnFlowAmounts(txn, registerOf));
    const today = localToday();
    /** A row's actions show on hover; a card has no hover (a phone), so its show always. */
    const hoverOnly = $derived(mode === "row" ? "opacity-0 group-hover/desc:opacity-100 focus:opacity-100" : "");
    const flagTip = $derived(flags.map((problem) => problem.message).join("; "));
    const dotClass = $derived(maxSeverity(flags) === "error" ? "bg-error" : maxSeverity(flags) === "warning" ? "bg-warning" : "bg-info");
    const pulseClass = "bg-primary/15 animate-pulse";
    // Distinct from BOTH hover (bg-base-200/60) and pulse (bg-primary/15 +
    // animate-pulse): a stronger tint plus an inset left rule that hover cannot
    // repaint. Inset box-shadow on the first <td> rather than a border on the
    // <tr>, because daisyUI's `.table` is border-collapse:separate (where row
    // borders are not painted) and a border-l would shift the content 4px.
    // The rule itself is part of `rowShadow`, stacked inside the review stripe
    // so the two coexist.
    const cursorClass = "bg-primary/25";
    const shadow = $derived(rowShadow(marker, cursor));
    const cursorCardClass = "ring-primary ring-2 ring-inset";
    // Mutually exclusive, and in this order. `hover:` carries a pseudo-class, so
    // it beats a plain background utility regardless of source order — hovering
    // the cursored row would otherwise make it look un-cursored.
    // In auto and detail modes every other transaction's band is faintly
    // tinted, so a long entry reads as one block; the cursor and the pulse
    // paint the whole band. Compact mode (`band` null) is unchanged.
    const bandClass = $derived(nested ? "bg-base-200/40" : band === true ? "bg-base-200/70" : "");
    /** The entry that closes a statement moves no money, so it stays in the background. */
    const quietClass = $derived(isStatementEntry(txn) ? "text-muted " : "");
    const rowClass = $derived(quietClass + (pulse ? pulseClass : cursor ? cursorClass : `${bandClass} hover:bg-base-200/60`));
    const lineClass = $derived(pulse ? pulseClass : cursor ? cursorClass : bandClass);
    const cardClass = $derived(pulse ? pulseClass : cursor ? cursorCardClass : "");
    /** An entry made from included CSV data is read-only wherever it shows. */
    const canEdit = $derived(editing.canEdit && txn.csv === undefined);
    const origin = $derived(csvNote(txn));

    /** What this row reads: the entry, or what is being saved over it. */
    const view = $derived(quickEdit.shown(txn));
    const beingSaved = $derived(view !== txn);
    /** The fields open on this row. */
    const quick = $derived(mode === "row" ? quickEdit.on(txn, nested) : null);
    /** Its fields have the room, so the selected row offers the editor only while they are closed. */
    const offersDetails = $derived(mode === "row" && cursor && canEdit && quick === null);

    // A refresh can put another transaction under this row; the draft is not its.
    $effect(() => {
        const now = txn;
        const half = nested;
        untrack(() => quickEdit.arrived(now, half));
    });
    // Scrolled out of the list, or another page: what was typed is saved.
    $effect(() => {
        const open = quick;
        if (open === null) return;
        // A microtask later: a teardown reads state as it was before the change
        // that caused it, and these fields may just have been closed.
        return () => queueMicrotask(() => quickEdit.target === open && quickEdit.save());
    });

    function openQuick(focus: QuickField, account?: string): void {
        const fields = quickFields(view, columns, !expandedRow && transfer === undefined, registerOf);
        quickEdit.open({...fields, account: account ?? fields.account, txn, half: nested, focus});
    }

    /** A field lost the focus: unless another of this row's has it now, the edit is done. */
    function leftField(): void {
        const open = quick;
        setTimeout(() => {
            const inside = document.activeElement?.closest("[data-quick-edit]") ?? null;
            if (inside === null && open !== null && quickEdit.target === open) quickEdit.save();
        }, 0);
    }

    /** Put the focus in a field that was opened for it, its text selected so that typing replaces it. */
    const takesFocus =
        (field: QuickField) =>
        (node: HTMLElement): void => {
            if (untrack(() => quick?.focus) !== field) return;
            const input = node.querySelector("input");
            input?.focus();
            input?.select();
        };

    /** The strip hangs under the row, or over it where the list or the window ends. */
    let stripAbove = $state(false);
    function placeStrip(node: HTMLElement): void {
        const row = node.closest("tr")?.getBoundingClientRect();
        const list = node.closest("[data-journal-list]")?.getBoundingClientRect();
        if (row === undefined) return;
        const end = Math.min(list?.bottom ?? Infinity, window.innerHeight);
        stripAbove = row.bottom + 2.5 * rootPx() > end;
    }

    function editDetails(): void {
        const index = txn.index;
        quickEdit.save();
        quickEdit.afterSave(() => txnModal.openEdit(index));
    }

    /** A card's tap: the detail sheet (read-only journals too), else the editor. */
    function openCard(): void {
        if (onDetail !== undefined) onDetail();
        else if (canEdit) txnModal.openEdit(txn.index);
    }

    function openFromCard(event: MouseEvent): void {
        if (event.target instanceof Element && event.target.closest("button, a, input, label") !== null) return;
        openCard();
    }

    /** A card's accounts in full, for its wrapping account lines: `from → to`, or the split's accounts ({@link accountsText}). */
    const cardAccounts = $derived.by((): string => {
        if (mode !== "card") return "";
        if (transfer !== undefined && ends !== null) return accountsText(transferFlow(ends, registerOf));
        const auto = generatedPostings(txn).length;
        const text = accountsText(accountFlow(txn, registerOf));
        return auto > 0 ? `${text} · +${auto} auto` : text;
    });
</script>

{#snippet descriptionContent()}
    <!-- Every row's description text starts at the same x: the
         transfer toggle hangs in the gutter to its left (row mode), the ⇄ icon
         follows the text, and expanded halves are told apart by their tint,
         not an indent. -->
    <div class="group/desc relative flex min-w-0 items-center gap-1.5">
        {#if transfer !== undefined}
            <button
                type="button"
                class={["btn btn-square shrink-0 btn-ghost btn-xs", mode === "row" && "absolute top-1/2 right-full mr-1 -translate-y-1/2"]}
                aria-expanded={expanded}
                aria-label={expanded ? "Collapse the transfer" : "Expand the transfer"}
                title={hint(expanded ? "Collapse" : "Show both halves", "l")}
                onclick={() => onToggle?.()}
                data-testid="transfer-toggle"
            >
                <ReviewIcon name={expanded ? "chevron-down" : "chevron-right"} class="h-3.5 w-3.5" />
            </button>
        {/if}
        {#if flags.length > 0}
            <span class="tooltip tooltip-right shrink-0" data-tip={flagTip}>
                <span class="block h-2 w-2 rounded-full {dotClass}" role="img" aria-label={flagTip}></span>
            </span>
        {/if}
        {#if legHead !== null && legHead.code !== ""}
            <!-- The code before the description, muted. -->
            <span class="shrink-0 text-muted" data-testid="txn-code">({legHead.code})</span>
        {/if}
        {#if quick?.description}
            <!-- With nothing before it, the field's own padding hangs to the left, so the text stays where it was. -->
            <div
                class={["relative min-w-0 grow", flags.length === 0 && (legHead === null || legHead.code === "") && "-ml-3"]}
                data-quick-edit
                {@attach takesFocus("description")}
            >
                <input
                    type="text"
                    class="input w-full min-w-0 text-xs input-xs"
                    bind:value={quickEdit.description}
                    aria-label="Edit description"
                    autocomplete="off"
                    onblur={leftField}
                />
                {#if quick.account === null}{@render quickStrip()}{/if}
            </div>
        {:else if canEdit}
            <!-- A card (narrow) opens the transaction's detail sheet:
                 an inline field in a card on a phone is too small to work in. -->
            <button
                type="button"
                class={["min-w-0 truncate text-left", mode === "row" && "cursor-text", beingSaved && "opacity-60"]}
                title={mode === "card" ? view.description : `Click to edit · ${view.description}`}
                onclick={mode === "card" ? openCard : () => openQuick("description")}
                data-quick-open={mode === "row" ? "" : undefined}
                data-testid="row-description"
            >
                {view.description || "(no description)"}
            </button>
            {@render linkIcon()}
            {@render partnerDate()}
            <CommentIndicator {txn} />
            {@render rejectionChips()}
            {#if findable}
                <button
                    type="button"
                    class={["btn btn-square shrink-0 btn-ghost btn-xs", hoverOnly]}
                    title={hint("Find a match for this transfer half", "⇧M")}
                    aria-label="Find a match"
                    onclick={() => onFindMatch?.()}
                    data-testid="row-find-match"
                >
                    <ReviewIcon name="link" class="h-3.5 w-3.5" />
                </button>
            {/if}
            {#if transfer !== undefined}
                <button
                    type="button"
                    class={["btn btn-square shrink-0 btn-ghost btn-xs", hoverOnly]}
                    title="Unlink the transfer"
                    aria-label="Unlink the transfer"
                    onclick={() => onUnlink?.()}
                    data-testid="transfer-unlink"
                >
                    <ReviewIcon name="unlink" class="h-3.5 w-3.5" />
                </button>
            {/if}
        {:else}
            <span class="truncate" title={txn.description}>{txn.description}</span>
            {#if origin !== null}
                <button
                    type="button"
                    class="badge shrink-0 cursor-pointer border-dashed badge-ghost badge-sm font-normal text-muted italic hover:badge-outline"
                    title={origin}
                    aria-label={origin}
                    onclick={() => onDetail?.()}
                    data-testid="csv-badge"
                >
                    csv
                </button>
            {/if}
            {@render linkIcon()}
            {@render partnerDate()}
            <CommentIndicator {txn} />
        {/if}
        {#if groupable}
            <!-- One line per account, on a long entry where an account repeats. -->
            <button
                type="button"
                class={["btn btn-square shrink-0 btn-ghost btn-xs", grouped ? "btn-active" : hoverOnly]}
                title={hint(grouped ? "Show every posting" : "Group by account", "⇧L")}
                aria-label={grouped ? "Show every posting" : "Group by account"}
                aria-pressed={grouped}
                onclick={() => onGroup?.()}
                data-testid="group-toggle"
            >
                ≡
            </button>
        {/if}
        {#if offersDetails}{@render detailsButton()}{/if}
    </div>
{/snippet}

{#snippet detailsButton()}
    <button
        type="button"
        class="btn ml-auto shrink-0 gap-1.5 btn-primary btn-xs"
        title={hint("Edit details", "↵")}
        aria-label="Edit details"
        onclick={editDetails}
        data-testid="edit-details"
    >
        <span>Edit<span class="hidden lg:inline">&nbsp;details</span></span>
        <kbd class="hidden font-sans opacity-80 lg:inline" aria-hidden="true">↵</kbd>
    </button>
{/snippet}

{#snippet quickStrip()}
    <!-- After the last field, so Tab goes description, category, buttons, out.
         It hangs over the next row rather than making this one taller, and a
         press on it leaves the focus where it was. Under the category it sits
         to the left of the field, clear of the list of accounts. -->
    <div
        class={[
            "absolute z-[5] flex items-center gap-1 rounded-box border border-base-300 bg-base-100 p-1 whitespace-nowrap shadow-md",
            stripAbove ? "bottom-full mb-1.5" : "top-full mt-1.5",
            quick?.description && quick.account !== null ? "right-full mr-1" : "left-0",
        ]}
        role="group"
        aria-label="Edit"
        data-quick-strip
        data-testid="quick-strip"
        {...{[TYPING_ATTRIBUTE]: ""}}
        {@attach placeStrip}
    >
        <button type="button" class="btn btn-ghost btn-xs" onclick={editDetails} onblur={leftField} data-testid="quick-details">Edit details</button>
        <button type="button" class="btn gap-1.5 btn-primary btn-xs" onclick={() => quickEdit.save()} onblur={leftField} data-testid="quick-save">
            Save <kbd class="font-sans opacity-80" aria-hidden="true">↵</kbd>
        </button>
        <button type="button" class="btn gap-1.5 btn-ghost btn-xs" onclick={() => quickEdit.cancel()} onblur={leftField} data-testid="quick-cancel">
            Cancel <kbd class="font-sans text-[0.65rem] opacity-70" aria-hidden="true">esc</kbd>
        </button>
    </div>
{/snippet}

{#snippet categoryField()}
    {#key quick?.account}
        <div class="min-w-0 grow" data-quick-edit {@attach takesFocus("category")}>
            <AccountInput
                bind:value={quickEdit.account}
                accountNames={journal.openAccountNames}
                size="xs"
                label="Edit category"
                placeholder={quick?.account ?? ""}
                onCommit={leftField}
            />
            {@render quickStrip()}
        </div>
    {/key}
{/snippet}

{#snippet linkIcon()}
    {#if transfer !== undefined || linked}
        <span class="shrink-0 text-info" title={transfer !== undefined ? "Linked transfer" : "Half of a linked transfer"} data-testid="transfer-icon">
            <ReviewIcon name="link" class="h-3.5 w-3.5" />
        </span>
    {/if}
{/snippet}

{#snippet partnerDate()}
    {#if partner !== null && partner.date !== txn.date}
        <span class="shrink-0 text-xs whitespace-nowrap text-muted" title="The other half is dated {partner.date}" data-testid="transfer-partner-date">
            → {shortDate(partner.date, today)}
        </span>
    {/if}
{/snippet}

{#snippet rejectionChips()}
    <!-- A rejected pair, remembered in the file. The least intrusive undo: a small ≠ that forgets it (the toolbar confirms). -->
    {#each rejections as value (value)}
        <button
            type="button"
            class="badge shrink-0 cursor-pointer badge-ghost badge-xs text-muted hover:text-base-content"
            title="Rejected as a transfer match (nomatch:{value}) — click to forget the rejection"
            aria-label="Forget rejection {value}"
            onclick={() => onForget?.(value)}
            data-testid="forget-rejection"
        >
            ≠
        </button>
    {/each}
{/snippet}

{#snippet accountsContent()}
    {#if transfer !== undefined && ends !== null}
        <div class="min-w-0" data-testid="transfer-accounts">
            <AccountsCell {txn} transferEnds={ends} compact={mode === "card"} {registerOf} />
        </div>
    {:else}
        <div class={["flex min-w-0 items-center gap-1.5", beingSaved && "opacity-60"]}>
            <!-- `relative`: the strip lines up with this column's edge, not with the field in it. -->
            <div class="relative min-w-0 grow">
                <AccountsCell
                    txn={view}
                    compact={mode === "card"}
                    onEdit={canEdit && mode === "row" ? (account) => openQuick("category", account) : undefined}
                    edited={quick?.account ?? null}
                    field={categoryField}
                    {registerOf}
                />
            </div>
            {#if offersDetails && !columns.description}{@render detailsButton()}{/if}
        </div>
    {/if}
{/snippet}

{#if expandedRow && legHead !== null}
    <!-- The header row, then the posting lines. Only the header
         carries `data-txn` and `aria-current`: it stands for the transaction.
         Its cells drop the table's hairline, so the band reads as one block
         under the hairline the previous band ends with. -->
    <tr
        class="h-10 {rowClass} [&>td]:border-b-0 [&>td:first-child]:[box-shadow:var(--row-shadow)]"
        style:--row-shadow={shadow}
        aria-current={cursor ? "true" : undefined}
        data-txn={txn.index}
        data-slot={at}
        data-transfer={transfer?.matchId}
        data-review-marker={marker ?? undefined}
        data-expanded=""
        data-quick-editing={quick !== null ? "" : undefined}
    >
        {#if columns.date}
            <td class="py-1 font-mono text-xs whitespace-nowrap text-base-content/80">{txn.date}</td>
        {/if}
        {#if columns.status}
            <td class="py-1"><StatusCell {txn} {reconciled} /></td>
        {/if}
        {#if columns.description}
            <td class="max-w-0 py-1">{@render descriptionContent()}</td>
        {/if}
        {#if columns.accounts}
            <td class="max-w-0 py-1">
                {#if legHead.factsText !== ""}
                    <div class="truncate text-xs text-muted" title={legHead.factsText} data-testid="header-facts">{legHead.factsText}</div>
                {/if}
            </td>
        {/if}
        {#if columns.amount}
            <!-- No amount on an expanded transaction; its lines carry them. -->
            <td class="py-1" colspan={debitCredit ? 2 : 1}></td>
        {/if}
        {#if pinned !== null}
            <RunningCells cell={running} {pinned} txnIndex={txn.index} txnDate={txn.date} />
        {/if}
    </tr>
    {#each clipped.rows as legRow, i (i)}
        <PostingLine
            row={legRow}
            label={accountLabels.get(legRow.line.account) ?? legRow.line.account}
            {columns}
            {debitCredit}
            {pinned}
            {at}
            {lineClass}
            {shadow}
            last={i === bandRows - 1}
        />
    {/each}
    {#if clipped.more > 0}
        <!-- The engine counted fewer rows than the lines need (a layout
             from before an edit): the band keeps its height and says so. -->
        <tr
            class={["h-7 [&>td]:py-0 [&>td:first-child]:[box-shadow:var(--row-shadow)]", clipped.filler > 0 && "[&>td]:border-b-0", lineClass]}
            style:--row-shadow={shadow}
            data-slot={at}
            data-testid="posting-more"
        >
            <td colspan={colCount} class="pl-7 text-xs text-muted" title="Open the transaction (Enter) to see every posting">+{clipped.more} more</td>
        </tr>
    {/if}
    {#each fillerRows as i (i)}
        <tr
            class={["h-7 [&>td]:py-0 [&>td:first-child]:[box-shadow:var(--row-shadow)]", i < clipped.filler - 1 && "[&>td]:border-b-0", lineClass]}
            style:--row-shadow={shadow}
            aria-hidden="true"
            data-slot={at}
            data-posting-filler=""
        >
            <td colspan={colCount}></td>
        </tr>
    {/each}
{:else if mode === "row"}
    <!-- `aria-current` rather than `aria-selected`: it is a GLOBAL aria
         attribute, so no role constraints apply, and it already has house
         precedent in RulesFileList. `aria-selected` would only be meaningful
         inside a role="grid", which would drag required row/gridcell roles
         across a <tbody> that also contains aria-hidden spacer rows. -->
    <tr
        class="h-10 {rowClass} [&>td:first-child]:[box-shadow:var(--row-shadow)]"
        style:--row-shadow={shadow}
        aria-current={cursor ? "true" : undefined}
        data-txn={txn.index}
        data-slot={at}
        data-transfer={transfer?.matchId}
        data-review-marker={marker ?? undefined}
        data-quick-editing={quick !== null ? "" : undefined}
    >
        {#if columns.date}
            <td class="py-1 font-mono text-xs whitespace-nowrap text-base-content/80">{txn.date}</td>
        {/if}
        {#if columns.status}
            <td class="py-1"><StatusCell {txn} {reconciled} /></td>
        {/if}
        {#if columns.description}
            <td class="max-w-0 py-1">{@render descriptionContent()}</td>
        {/if}
        {#if columns.accounts}
            <td class="max-w-0 py-1">{@render accountsContent()}</td>
        {/if}
        {#if columns.amount}
            <td class="py-1" colspan={debitCredit ? 2 : 1}><AmountCell {amounts} /></td>
        {/if}
        {#if pinned !== null}
            <RunningCells cell={running} {pinned} txnIndex={txn.index} txnDate={txn.date} />
        {/if}
    </tr>
{:else}
    <!-- The narrow list: three lines a phone can read rather than
         five squeezed columns. Line one is when · what · how much; lines two
         and three, muted, are where (the accounts, in full, wrapping onto the
         third line when they need it), then the status. Tags wait for the detail sheet. The card
         is `h-20`, which `LIST_GEOMETRY_REM` windows by: accounts that would
         need a fourth line end in an ellipsis, and a second commodity
         collapses to "+1" rather than growing it.
         A ring, not a background: the card already has `bg-base-200`. -->
    <!-- A tap anywhere on the card that is not one of its own controls opens
         the transaction's detail sheet; the description button is the
         keyboard's way in. -->
    <!-- A finger can also swipe it (SwipeCard): right for the leading action,
         left for Edit and Delete, and a long press goes straight to Edit. -->
    <SwipeCard
        id={txn.index}
        enabled={canEdit && swipe !== null}
        leading={swipe?.leading ?? null}
        trailing={swipe?.trailing ?? []}
        onLongPress={swipe?.onLongPress}
        class={["mb-2 h-20", nested && "ml-4"]}
    >
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <article
            class={["card relative h-full overflow-hidden bg-base-200", (canEdit || onDetail !== undefined) && "cursor-pointer", cardClass]}
            onclick={openFromCard}
            aria-current={cursor ? "true" : undefined}
            data-txn={txn.index}
            data-slot={at}
            data-transfer={transfer?.matchId}
            data-review-marker={marker ?? undefined}
            data-testid="journal-card"
        >
            {#if marker !== null}
                <span class="absolute inset-y-0 left-0 w-[3px]" style:background={stripeColor(marker)} aria-hidden="true"></span>
            {/if}
            <!-- `@container`: the card's own width, in rem, decides how its lines
                 split. Below 16rem (a phone at a big interface scale) the date
                 leaves line one to the description and opens the accounts line,
                 and the status follows the accounts instead of taking
                 a column beside them. -->
            <div class="@container flex h-full min-w-0 flex-col justify-center gap-0.5 px-3">
                <div class="flex min-w-0 items-center gap-2">
                    {#if columns.date}
                        <span class="shrink-0 text-xs whitespace-nowrap text-muted tabular-nums @max-[16rem]:hidden" title={txn.date} data-testid="card-date">
                            {cardDate(txn.date, today)}
                        </span>
                    {/if}
                    <div class="min-w-0 grow text-sm font-medium">{@render descriptionContent()}</div>
                    {#if columns.amount}
                        <span
                            class="flex shrink-0 items-baseline gap-1 font-mono text-sm tabular-nums"
                            title={amounts.map((amount) => formatAmount(amount)).join("\n")}
                        >
                            {#if amounts.length === 0}
                                <span class="text-muted">&mdash;</span>
                            {:else}
                                <span class={["whitespace-nowrap", amounts[0].qty.m < 0n && "text-error-text"]}>{formatAmount(amounts[0])}</span>
                                {#if amounts.length > 1}<span class="text-xs text-muted">+{amounts.length - 1}</span>{/if}
                            {/if}
                        </span>
                    {/if}
                </div>
                <div class="flex min-w-0 items-start gap-2 text-xs leading-4 text-muted">
                    <!-- Plain text, not chips: chips cannot wrap, and a phone needs
                         the whole name, not its last segment. -->
                    <p class="line-clamp-2 min-w-0 grow [overflow-wrap:anywhere]" title={cardAccounts}>
                        {#if columns.date}<span class="hidden tabular-nums @max-[16rem]:inline">{cardDate(txn.date, today)} · </span>{/if}
                        {#if columns.accounts}<span data-testid="card-accounts">{cardAccounts}</span>{/if}
                        {#if columns.status && txn.status !== "unmarked"}<span class="hidden @max-[16rem]:inline">
                                · {reconciled ? "reconciled" : txn.status}
                            </span>{/if}
                    </p>
                    {#if pinned !== null || columns.status}
                        <div class="flex max-w-[40%] shrink-0 flex-col items-end gap-0.5 @max-[16rem]:hidden">
                            <div class="flex items-center gap-2">
                                {#if pinned !== null}
                                    <RunningCells cell={running} {pinned} txnIndex={txn.index} txnDate={txn.date} mode="card" />
                                {/if}
                                <!-- A badge, not the cycling button: a tap on it is a tap on
                                     the card, which opens the sheet. -->
                                {#if columns.status}<span class="shrink-0"><StatusBadge status={txn.status} {reconciled} /></span>{/if}
                            </div>
                        </div>
                    {/if}
                </div>
                {#if pinned !== null}
                    <!-- The pinned balance has no inline form: below 16rem it gets a line of its own. -->
                    <div class="hidden justify-end text-xs @max-[16rem]:flex">
                        <RunningCells cell={running} {pinned} txnIndex={txn.index} txnDate={txn.date} mode="card" />
                    </div>
                {/if}
            </div>
        </article>
    </SwipeCard>
{/if}
