<!-- Quick log (`q`, `mod+l`, the + button).
     One line, read back by the server as you type: a tracker's entry
     (`3.1 run type:trail yesterday ; hill loop`) or a money entry (`cash $5
     coffee`, always shown as the transaction it writes). `Enter` writes only
     the entry shown; a newer line is read first.

     Ten slots: 1–5 pinned favourites, 6–0 the trackers logged last. `⌘⌥1`–
     `⌘⌥0` pick one (here, or from anywhere); then a number and `Enter`, or
     `space` to check a check off. `⌘⌥P` pins or unpins what is picked or
     shown. `Backspace` on an empty line drops the pick.

     The date chip is the entry's date: a date word in the line (`yesterday`,
     `mon`, `12-03`, ISO) moves it; the chip can be changed itself. A money
     word naming several accounts lists them, and so does a line that several
     journals can take: `↑`/`↓` and `Enter` pick.

     Full entry: `Tab` from the line (when there's no name to
     complete), the toggle, or `Q` from anywhere turns the line into a form
     of several rows (FullEntry), starting from what the line read. Templates
     (transactions tagged `template:NAME`) are found by name as you type:
     `Tab` opens the first, prefilled. A template can be pinned (`⌘⌥P` while
     it is open) and shows in the recents once used. -->
<script lang="ts">
    import {imeComposing} from "#ui/keys/ime.js";
    import {onMount, tick, untrack} from "svelte";
    import {app} from "#lib/app.svelte.js";
    import {dismissible} from "#ui/keys/dismissible.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {quickLog, savePinned, type QuickInput} from "../api.js";
    import {complete, completions, shiftDate} from "../format.js";
    import {blankDraft, draftFromPreview, draftFromTemplate, draftText, matchTemplates, type EntryDraft} from "../fullentry.js";
    import {
        answerAsk,
        dayLabel,
        favouriteOf,
        isPinEvent,
        pinnedOf,
        signature,
        slotHint,
        slotLabel,
        slotOfEvent,
        templateFavourite,
        togglePin,
    } from "../quicklog.js";
    import {track} from "../store.svelte.js";
    import type {EntryAnswer, Favourite, QuickAsk, QuickPlace, QuickPreview, Slot, Template} from "../types.js";
    import FullEntry from "./FullEntry.svelte";

    /** Full entry's row keys, live while the form is shown; they show in `?` help. */
    const inForm = (): boolean => form !== null;
    registerKeys({
        id: "quick-log",
        priority: PRIORITY.overlay,
        modal: true,
        bindings: [
            {keys: "mod+Enter", label: "Full entry: add a row", group: "Metrics", fields: true, enabled: inForm, run: () => form?.addRow()},
            {keys: "mod+Backspace", label: "Full entry: remove the row", group: "Metrics", fields: true, enabled: inForm, run: () => form?.dropRow()},
            {keys: "alt+ArrowUp", label: "Full entry: move the row up", group: "Metrics", fields: true, enabled: inForm, run: () => form?.shiftRow(-1)},
            {keys: "alt+ArrowDown", label: "Full entry: move the row down", group: "Metrics", fields: true, enabled: inForm, run: () => form?.shiftRow(1)},
        ],
    });

    const PREVIEW_MS = 150;
    const SLOT_HINT = slotHint();

    let line = $state("");
    let pick = $state<Slot | null>(null);
    /** The date chip's word; "" is today. */
    let dateWord = $state("");
    let editingDate = $state(false);
    let dateDraft = $state("");
    let preview = $state<{sig: string; value: QuickPreview} | null>(null);
    let ask = $state<{sig: string; value: QuickAsk; selected: number} | null>(null);
    let which = $state<{sig: string; value: QuickPlace[]; selected: number} | null>(null);
    /** The journal chosen for a line several can take. */
    let journal = $state<string | null>(null);
    let problem = $state<string | null>(null);
    let busy = $state(false);
    let input = $state<HTMLInputElement | null>(null);
    let timer: ReturnType<typeof setTimeout> | undefined;
    let asked = 0;
    /** The full entry form, when shown. */
    let full = $state<EntryDraft | null>(null);
    let form = $state<ReturnType<typeof FullEntry> | null>(null);
    let fullDate = $state<string | null>(null);
    /** What the full entry form opened with: anything else in it is the user's. */
    let openedWith = "";
    /** What was asked for that would drop a changed form; asking again, or Discard, does it. */
    let leaving = $state<(() => void) | null>(null);

    const slots = $derived(track.slots ?? []);
    const names = $derived(track.trackers.map((t) => ({account: t.account, leaf: t.leaf})));
    const suggestions = $derived(pick === null ? completions(line, names) : []);
    const pickFavourite = $derived<Favourite | null>(
        pick === null ? null : {account: pick.account, from: pick.from, commodity: pick.commodity, journal: pick.journal}
    );
    const sig = $derived(signature(line, dateWord, pickFavourite, journal));
    const current = $derived(preview !== null && preview.sig === sig ? preview.value : null);
    const currentAsk = $derived(ask !== null && ask.sig === sig ? ask : null);
    const currentWhich = $derived(which !== null && which.sig === sig ? which : null);
    const today = track.today();
    const yesterday = shiftDate(today, -1);
    const chipDate = $derived((full !== null ? fullDate : current?.date) ?? (dateWord === "" ? today : null));
    const templates = $derived(track.entryData?.templates ?? []);
    const found = $derived(pick === null && full === null ? matchTemplates(line, templates) : []);

    function close(): void {
        clearTimeout(timer);
        track.quickOpen = false;
        track.quickSlot = null;
    }

    /** Do `then`, asking first when it would drop a changed full entry. */
    function leave(then: () => void): void {
        if (leaving === null && full !== null && draftText(full) !== openedWith) {
            leaving = then;
            return;
        }
        leaving = null;
        then();
    }

    // Typing again takes the question away.
    const typed = $derived(full === null ? null : draftText(full));
    $effect(() => {
        void typed;
        untrack(() => (leaving = null));
    });

    onMount(() => {
        if (track.quickFull) openFull(blankDraft());
        else input?.focus();
        const data = track.entryData === null ? track.loadEntryData() : Promise.resolve(track.entryData);
        void Promise.all([track.loadSlots(), data]).then(([loaded]) => {
            const wanted = track.quickSlot;
            if (wanted !== null) choose(loaded.find((s) => s.key === wanted) ?? null, wanted);
        });
    });

    /** Pick `slot` (digit `key` when it is empty or gone); a template's opens full entry. A changed full entry is asked about first. */
    function choose(slot: Slot | null, key: number): void {
        if (slot === null) {
            problem = `Slot ${SLOT_HINT}${key} is empty. Type an entry, then ${SLOT_HINT}P pins it.`;
            return;
        }
        leave(() => take(slot));
    }

    function take(slot: Slot): void {
        if (slot.missing) {
            problem = `${slotLabel(slot)} isn't in these books any more. ${SLOT_HINT}P unpins it once picked.`;
        } else problem = null;
        if (slot.template !== null && !slot.missing) {
            const template = templates.find((t) => t.name === slot.template);
            if (template !== undefined) {
                useTemplate(template);
                return;
            }
        }
        full = null;
        pick = slot;
        input?.focus();
    }

    /** Show the full entry form with `draft`, and focus its first field. */
    function openFull(draft: EntryDraft): void {
        full = draft;
        openedWith = draftText(draft);
        problem = null;
        void tick().then(() => form?.focusFirst());
    }

    /** Full entry, prefilled from `template`. */
    function useTemplate(template: Template): void {
        pick = null;
        line = "";
        openFull(draftFromTemplate(template));
    }

    /** The quick line becomes a full entry: what it read, else an empty form. */
    function toFull(): void {
        if (full !== null) return;
        openFull(current === null ? blankDraft() : draftFromPreview(current));
    }

    /** Back to the one-line logger. */
    function toLine(): void {
        full = null;
        void tick().then(() => input?.focus());
    }

    function written(answer: EntryAnswer, draft: EntryDraft): void {
        if (answer.logged !== undefined) track.afterLog(answer.preview.journal, answer.logged, draft.description === "" ? "entry" : `“${draft.description}”`);
        if (draft.saveAs) app.say(`Saved the template ${draft.saveName.trim()}. ${SLOT_HINT}P pins it once open.`);
        close();
        track.slots = null;
        track.entryData = null;
        void track.load();
    }

    function request(log: boolean): QuickInput {
        const body: QuickInput = {line, today, log};
        if (dateWord.trim() !== "") body.date = dateWord.trim();
        if (pick !== null) {
            body.pick = {account: pick.account};
            if (pick.from !== null) body.pick.from = pick.from;
            if (pick.commodity !== null) body.pick.commodity = pick.commodity;
            if (pick.journal !== null && !pick.missing) body.pick.journal = pick.journal;
        }
        if (journal !== null) body.journal = journal;
        return body;
    }

    /** Read the current line back (no write). */
    async function read(): Promise<void> {
        const mine = ++asked;
        const at = sig;
        try {
            const answer = await quickLog(request(false));
            if (mine !== asked) return;
            problem = null;
            preview = answer.preview === undefined ? null : {sig: at, value: answer.preview};
            ask = answer.ask === undefined ? null : {sig: at, value: answer.ask, selected: 0};
            which = answer.which === undefined ? null : {sig: at, value: answer.which, selected: 0};
        } catch (e) {
            if (mine !== asked) return;
            preview = null;
            ask = null;
            which = null;
            problem = e instanceof Error ? e.message : String(e);
        }
    }

    // Read the line back a moment after typing stops (or the pick or date changes).
    $effect(() => {
        void sig;
        clearTimeout(timer);
        if (line.trim() === "" && pick === null) {
            untrack(() => {
                preview = null;
                ask = null;
                which = null;
                // An empty slot's word stays until something is typed.
                if (problem?.startsWith("Slot") !== true) problem = null;
            });
            return;
        }
        timer = setTimeout(() => void read(), PREVIEW_MS);
        return () => clearTimeout(timer);
    });

    async function submit(): Promise<void> {
        if (busy || (line.trim() === "" && pick === null)) return;
        // Only the entry shown is written: a newer line is read first.
        if (current === null) {
            clearTimeout(timer);
            await read();
            return;
        }
        busy = true;
        asked += 1;
        try {
            const answer = await quickLog(request(true));
            if (answer.logged !== undefined && answer.preview !== undefined) {
                const what = answer.preview.type === "money" ? answer.preview.amount : answer.preview.value;
                track.afterLog(answer.preview.journal, answer.logged, what);
            }
            line = "";
            close();
            track.slots = null;
            await track.load();
        } catch (e) {
            problem = e instanceof Error ? e.message : String(e);
        } finally {
            busy = false;
        }
    }

    async function pin(): Promise<void> {
        const favourite =
            full !== null
                ? full.template === null
                    ? null
                    : templateFavourite(full.template)
                : (pickFavourite ?? (current === null ? null : favouriteOf(current)));
        if (favourite === null) {
            problem =
                full !== null
                    ? `Only a template can be pinned from full entry: save this one as a template, then open it (${SLOT_HINT}P).`
                    : `Pick or type an entry first; ${SLOT_HINT}P pins it.`;
            return;
        }
        const change = togglePin(pinnedOf(slots), favourite);
        if ("error" in change) {
            problem = change.error;
            return;
        }
        try {
            track.slots = await savePinned(change.pinned);
            app.say(change.said);
            // A pick that was unpinned stays picked, as what it is.
            if (pick !== null)
                pick =
                    track.slots.find(
                        (s) => s.account === pick?.account && s.from === pick?.from && s.template === pick?.template && s.journal === pick?.journal
                    ) ?? pick;
        } catch (e) {
            problem = e instanceof Error ? e.message : String(e);
        }
    }

    function answer(account: string | undefined): void {
        if (currentAsk === null || account === undefined) return;
        line = answerAsk(line, currentAsk.value.word, account);
        ask = null;
    }

    function choosePlace(place: QuickPlace | undefined): void {
        if (place === undefined) return;
        journal = place.journal;
        which = null;
        input?.focus();
    }

    /** Anywhere in the dialog: `⌘⌥1`–`⌘⌥0` pick a slot, `⌘⌥P` pins. */
    function onDialogKey(event: KeyboardEvent): void {
        const slot = slotOfEvent(event);
        if (slot !== null) {
            event.preventDefault();
            // Slots still loading (just opened, or reloading after a write): pick once they're in.
            if (track.slots === null) void track.loadSlots().then((loaded) => choose(loaded.find((s) => s.key === slot) ?? null, slot));
            else choose(slots.find((s) => s.key === slot) ?? null, slot);
        } else if (isPinEvent(event)) {
            event.preventDefault();
            void pin();
        }
    }

    function onkeydown(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (slotOfEvent(event) !== null || isPinEvent(event)) return;
        if (currentAsk !== null && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            const n = currentAsk.value.candidates.length;
            const step = event.key === "ArrowDown" ? 1 : -1;
            ask = {...currentAsk, selected: (currentAsk.selected + step + n) % n};
            return;
        }
        if (currentWhich !== null && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            const n = currentWhich.value.length;
            const step = event.key === "ArrowDown" ? 1 : -1;
            which = {...currentWhich, selected: (currentWhich.selected + step + n) % n};
            return;
        }
        if (event.key === "Enter") {
            event.preventDefault();
            if (currentAsk !== null) answer(currentAsk.value.candidates[currentAsk.selected]);
            else if (currentWhich !== null) choosePlace(currentWhich.value[currentWhich.selected]);
            // A line that reads as no entry but names one template opens it.
            else if (current === null && found.length === 1) useTemplate(found[0]);
            else void submit();
        } else if (event.key === " " && line === "" && pick?.trackerKind === "check") {
            event.preventDefault();
            void submit();
        } else if (event.key === "Backspace" && line === "" && pick !== null) {
            event.preventDefault();
            pick = null;
            problem = null;
        } else if (event.key === "Tab" && !event.shiftKey && suggestions.length > 0) {
            event.preventDefault();
            line = complete(line, suggestions[0]);
        } else if (event.key === "Tab" && !event.shiftKey && pick === null) {
            // No name to complete: a template the line names, else full entry.
            event.preventDefault();
            const template = found[0];
            if (template !== undefined) useTemplate(template);
            else toFull();
        }
    }

    function startDate(): void {
        dateDraft = dateWord;
        editingDate = true;
    }

    function onDateKey(event: KeyboardEvent): void {
        if (imeComposing(event)) return;
        if (event.key === "Enter") {
            event.preventDefault();
            dateWord = dateDraft.trim().toLowerCase() === "today" ? "" : dateDraft.trim();
            editingDate = false;
            if (full === null) input?.focus();
            else void form?.focusFirst();
        } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            editingDate = false;
            if (full === null) input?.focus();
            else void form?.focusFirst();
        }
    }

    /** Where it goes, when there is a choice of books. */
    const inPlace = (entry: QuickPreview): string => (entry.place === null || entry.place === undefined ? "" : ` in ${entry.place}`);

    /** Focus the date field once it is drawn. */
    function focusOnMount(node: HTMLInputElement): void {
        node.focus();
        node.select();
    }
</script>

<div
    class="modal-open modal items-start pt-[12vh]"
    role="dialog"
    aria-modal="true"
    aria-label="Quick log"
    data-testid="quick-log"
    use:dismissible={{onDismiss: () => leave(leaving ?? close), trap: true}}
>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-box flex flex-col gap-3 {full === null ? 'max-w-xl' : 'max-w-4xl'}" onkeydown={onDialogKey}>
        <div class="flex items-center gap-2">
            {#if full !== null}
                <h3 class="mr-auto truncate font-semibold" data-testid="full-entry-title">
                    {full.template === null ? "Full entry" : `From the template ${full.template}`}
                </h3>
            {:else}
                <label class="input min-w-0 flex-1">
                    {#if pick !== null}
                        <span class="badge max-w-[50%] truncate badge-primary" data-testid="quick-log-pick" title={slotLabel(pick)}>{slotLabel(pick)}</span>
                    {:else}
                        <span class="text-base-content/60">Log</span>
                    {/if}
                    <input
                        bind:this={input}
                        class="grow"
                        placeholder={pick === null
                            ? "3.1 run yesterday · cash $5 coffee"
                            : pick.trackerKind === "check"
                              ? "space checks it off"
                              : "a number, then Enter"}
                        autocomplete="off"
                        spellcheck="false"
                        bind:value={line}
                        {onkeydown}
                        aria-describedby="quick-log-status"
                        data-testid="quick-log-input"
                    />
                </label>
            {/if}
            {#if editingDate}
                <input
                    class="input w-36"
                    aria-label="Date: yesterday, mon, 12-03"
                    placeholder="yesterday, mon, 12-03"
                    bind:value={dateDraft}
                    onkeydown={onDateKey}
                    onblur={() => (editingDate = false)}
                    use:focusOnMount
                    data-testid="quick-log-date-input"
                />
            {:else}
                <button
                    type="button"
                    class="badge h-auto badge-outline py-1"
                    data-control
                    onclick={startDate}
                    title="Change the date"
                    data-testid="quick-log-date"
                >
                    {chipDate === null ? dateWord : dayLabel(chipDate, today, yesterday)}
                    {#if chipDate !== null && chipDate !== today && chipDate !== yesterday}<span class="text-base-content/60 tabular-nums">
                            {chipDate}
                        </span>{/if}
                </button>
            {/if}
            <button
                type="button"
                class="btn btn-ghost btn-xs"
                data-control
                onclick={() => (full === null ? toFull() : leave(toLine))}
                title={full === null ? "Several rows in one entry (Tab from the line)" : "Back to the one-line logger"}
                data-testid="quick-log-mode"
            >
                {full === null ? "Full entry" : "Quick line"}
            </button>
        </div>

        {#if leaving !== null}
            <div class="flex items-center gap-2 rounded bg-warning/15 px-3 py-2 text-sm" role="alert" data-testid="quick-log-confirm-discard">
                <span class="mr-auto">Discard your changes? Escape again discards.</span>
                <button type="button" class="btn btn-warning btn-xs" data-control onclick={() => leaving !== null && leave(leaving)}>Discard</button>
                <button type="button" class="btn btn-xs" data-control onclick={() => (leaving = null)}>Keep editing</button>
            </div>
        {/if}
        {#if full !== null}
            <FullEntry bind:this={form} bind:draft={full} {dateWord} onWritten={written} onDate={(date) => (fullDate = date)} />
        {:else}
            {#if suggestions.length > 0}
                <p class="text-xs text-base-content/60">
                    <kbd class="kbd kbd-xs">Tab</kbd>
                    {suggestions.join(" · ")}
                </p>
            {/if}

            <div class="flex items-start gap-2">
                <div id="quick-log-status" aria-live="polite" class="min-h-6 min-w-0 flex-1 text-sm">
                    {#if problem !== null && found.length === 0}
                        <p class="text-error" data-testid="quick-log-error">{problem}</p>
                    {:else if currentAsk !== null}
                        <div data-testid="quick-log-ask">
                            <p>
                                <code>{currentAsk.value.word}</code> could be any of these: <kbd class="kbd kbd-xs">↑</kbd><kbd class="kbd kbd-xs">↓</kbd> and
                                <kbd class="kbd kbd-xs">Enter</kbd> pick one.
                            </p>
                            <ul class="menu w-full p-0" role="listbox" aria-label="Accounts for {currentAsk.value.word}">
                                {#each currentAsk.value.candidates as candidate, i (candidate)}
                                    <li role="option" aria-selected={i === currentAsk.selected}>
                                        <button type="button" data-control class:menu-active={i === currentAsk.selected} onclick={() => answer(candidate)}>
                                            {candidate}
                                        </button>
                                    </li>
                                {/each}
                            </ul>
                        </div>
                    {:else if currentWhich !== null}
                        <div data-testid="quick-log-which">
                            <p>
                                Several journals can take this: <kbd class="kbd kbd-xs">↑</kbd><kbd class="kbd kbd-xs">↓</kbd> and
                                <kbd class="kbd kbd-xs">Enter</kbd> pick one.
                            </p>
                            <ul class="menu w-full p-0" role="listbox" aria-label="Journals">
                                {#each currentWhich.value as place, i (place.journal)}
                                    <li role="option" aria-selected={i === currentWhich.selected}>
                                        <button
                                            type="button"
                                            data-control
                                            class:menu-active={i === currentWhich.selected}
                                            title={place.journal}
                                            onclick={() => choosePlace(place)}
                                        >
                                            {place.name}
                                        </button>
                                    </li>
                                {/each}
                            </ul>
                        </div>
                    {:else if current !== null && current.type === "money"}
                        <div data-testid="quick-log-preview" data-type="money">
                            <pre class="rounded-box bg-base-200 p-2 text-xs" data-testid="quick-log-entry">{current.text}</pre>
                            <p class="text-base-content/60"><kbd class="kbd kbd-xs">Enter</kbd> writes this entry{inPlace(current)}</p>
                        </div>
                    {:else if current !== null && current.type === "tracker"}
                        <p data-testid="quick-log-preview" data-type="tracker">
                            <strong>{current.tracker}</strong>
                            {current.value} on {current.date}{inPlace(current)}{#each current.tags as tag (tag.name)}&ensp;<code>
                                    {tag.name}:{tag.value}
                                </code>{/each}{#if current.note !== ""}&ensp;“{current.note}”{/if}
                            <span class="text-base-content/60">— <kbd class="kbd kbd-xs">Enter</kbd> logs it</span>
                        </p>
                    {:else}
                        <p class="text-base-content/60">
                            A tracker and a value (<code>3.1 run</code>), or money (<code>cash $5 coffee</code>); tags (<code>name:value</code>), a date and
                            <code>; a note</code>, in any order.
                        </p>
                    {/if}
                </div>
                <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    data-control
                    disabled={busy || current === null}
                    onclick={() => void submit()}
                    data-testid="quick-log-submit"
                >
                    Log
                </button>
            </div>

            {#if found.length > 0}
                <ul class="flex flex-col gap-1 text-sm" aria-label="Templates" data-testid="quick-log-templates">
                    {#each found as template, i (template.journal + template.name)}
                        <li>
                            <button
                                type="button"
                                data-control
                                class="btn w-full justify-start btn-ghost btn-sm"
                                onclick={() => useTemplate(template)}
                                data-testid="quick-log-template"
                                data-name={template.name}
                            >
                                {#if i === 0 && suggestions.length === 0}<kbd class="kbd kbd-xs">Tab</kbd>{/if}
                                <span class="truncate">{template.name}</span>
                                <span class="truncate text-base-content/60">
                                    template · {template.rows.length}
                                    {template.rows.length === 1 ? "row" : "rows"}
                                </span>
                            </button>
                        </li>
                    {/each}
                </ul>
            {/if}
        {/if}

        {#if slots.length > 0}
            <ul class="grid grid-cols-1 gap-1 text-sm sm:grid-cols-2" aria-label="Favourites" data-testid="quick-log-slots">
                {#each slots as slot (slot.key)}
                    <li>
                        <button
                            type="button"
                            data-control
                            class="btn w-full justify-start btn-ghost btn-sm {pick?.key === slot.key ? 'btn-active' : ''} {slot.missing ? 'opacity-50' : ''}"
                            title={slot.kind === "pinned" ? "Pinned" : "Recent"}
                            onclick={() => choose(slot, slot.key)}
                            data-testid="quick-log-slot"
                            data-key={slot.key}
                            data-kind={slot.kind}
                        >
                            <kbd class="kbd kbd-xs">{SLOT_HINT}{slot.key}</kbd>
                            <span class="truncate">{slotLabel(slot)}</span>
                            {#if slot.commodity !== null && slot.commodity !== undefined}<span class="text-base-content/60">{slot.commodity}</span>{/if}
                            {#if slot.kind === "pinned"}<span class="ml-auto text-xs text-base-content/50" aria-label="pinned">★</span>{/if}
                        </button>
                    </li>
                {/each}
            </ul>
        {/if}
        <p class="text-xs text-base-content/60"><kbd class="kbd kbd-xs">{SLOT_HINT}P</kbd> pins or unpins the picked or shown entry (five pins).</p>
    </div>
    <button type="button" class="modal-backdrop" data-control aria-label="Close" onclick={() => leave(leaving ?? close)}></button>
</div>
