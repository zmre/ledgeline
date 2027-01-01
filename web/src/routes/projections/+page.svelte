<script lang="ts">
    // The Projections tab: a what-if you can edit, and the runway it implies.
    //
    // Top half is the scenario read forward as the runway and the three
    // official statements; bottom half is the editable list they are made of.
    // High level first: a reader starts at the answer and drills down to the
    // entries behind it — a click on an account in any statement narrows the
    // list to the entries that post to it, and the engine's verdicts against
    // recent history (`unusual`) put a pill on any rule whose amount looks
    // out of line. They are one subject read two ways, so they share a page
    // and a recompute: every edit bumps the store's revision and schedules one
    // debounced `POST /api/projections/run`, and the charts above say so while
    // it is in flight rather than showing a projection of a list that has
    // since changed.
    //
    // The controls, the URL mirroring and the load effect follow
    // `routes/budget/+page.svelte` verbatim — same `searchMirror`, same
    // `onServerReady` latch, same `{url, nonce, query}` load key (FE-5d: a
    // reconnect usually leaves the URL identical, so keying on it alone means a
    // page never retries after one).
    //
    // # Where a scenario lives
    //
    // A scenario is an ordinary journal file that nothing includes, so it can be
    // edited, diffed and read by hledger itself. `fileStore` owns which file the
    // one on screen came from; `scenarioStore` owns the scenario. The two meet
    // in exactly three places, and nowhere else:
    //
    //   load  → `fileStore.open`   → `scenarioStore.adopt`
    //   save  → `fileStore.save`   → `scenarioStore.adopt` of the echo,
    //                                unless an edit landed meanwhile
    //   seed  → `scenarioStore.ensureSeeded`, which declines over `dirty` work
    //
    // On the first mount after a page load (a launch, a reload, a File→Open)
    // the tab opens the DEFAULT scenario, if one is starred: the
    // file whose header says `; default-scenario: true`. Without one, or if it
    // cannot be opened, it reopens whatever was last loaded
    // (`settings.lastProjectionId` — per-ledger view state rather
    // than `prefs.toml`), and failing that it seeds. A remembered id that no
    // longer names a file is not an error: it is forgotten and the tab seeds
    // instead, which is where a user who deleted a file outside Ledgeline should
    // end up. Coming back to the tab within a session opens NOTHING: whatever
    // was on screen, unsaved edits included, is still in `scenarioStore`.
    import {onMount, tick, untrack} from "svelte";
    import AsyncSection from "#ui/components/AsyncSection.svelte";
    import FoldedControls from "#ui/components/FoldedControls.svelte";
    import ChoiceNotKept from "#lib/components/ChoiceNotKept.svelte";
    import CommoditiesControl from "#lib/components/CommoditiesControl.svelte";
    import {
        choiceLabel,
        choiceNote,
        choiceOffer,
        commodityQuery,
        followRemembered,
        isAsRecorded,
        offersChoice,
        showsChoice,
        type CommodityChoice,
    } from "#lib/components/commodityChoice.js";
    import DepthSlider from "#lib/insights/DepthSlider.svelte";
    import {fileStore} from "#lib/projections/fileStore.svelte.js";
    import {editorBinding} from "#lib/externalEditor/binding.js";
    import {registerKeys} from "#ui/keys/keymap.svelte.js";
    import {PRIORITY} from "#ui/keys/types.js";
    import {defaultBlocker, defaultConflict, effectiveDefault, openingSteps, type OpeningSource} from "#lib/projections/opening.js";
    import {defaultProjectionParams, projectionParamsToSearch, searchToProjectionParams, type ProjectionParams} from "#lib/projections/params.js";
    // Compare vs actuals.
    import {compareActive} from "#lib/projections/params.js";
    import {comparisonWarnings, dayLabel, seedNote} from "#lib/projections/compareView.js";
    import {assetRowsByGroup} from "#lib/projections/projectionView.js";
    import {sameProjectionQuery, scenarioStore, scenarioTableView, type ProjectionWindow} from "#lib/projections/scenarioStore.svelte.js";
    import ProjectionReports from "#lib/projections/ui/ProjectionReports.svelte";
    import ScenarioList from "#lib/projections/ui/list/ScenarioList.svelte";
    import SaveScenarioDialog from "#lib/projections/ui/SaveScenarioDialog.svelte";
    import ScenarioFileBar from "#lib/projections/ui/ScenarioFileBar.svelte";
    import type {ScenarioFile} from "#lib/projections/types.js";
    import {noticeVerdicts, unusualLabel} from "#lib/projections/unusual.js";
    import {bucketStart, today} from "#lib/reports/periods.js";
    import {MAX_COUNT} from "#lib/reports/ui/params.js";
    import {dataView} from "#lib/stores/loadState.js";
    import {journal} from "#lib/stores/journal.svelte.js";
    import {loadJournalWhenReady, onServerReady} from "#lib/stores/serverWatch.svelte.js";
    import {settings} from "#lib/stores/settings.svelte.js";
    import {pollWhileVisible} from "#lib/stores/visiblePoll.js";
    import {searchMirror} from "#lib/url/searchSync.js";

    const startingParams = (): ProjectionParams => defaultProjectionParams(settings.reportCommodities.projections);
    let params = $state<ProjectionParams>(startingParams());
    let restored = $state(false);
    let unfolded = $state(false);
    // The Accounts tab's chosen accounts and closed rows. Held here, not in
    // ProjectionReports: AsyncSection unmounts it on every re-run.
    let accountFilter = $state<ReadonlySet<string>>(new Set());
    let accountsCollapsed = $state<ReadonlySet<string>>(new Set());
    /**
     * The scenario list's account filter: subtree roots, empty for all. Set by
     * a click on a report's account; page state, never the URL, like every
     * account name this page holds.
     */
    let listAccounts = $state<ReadonlySet<string>>(new Set());
    /** The scenario list's panel: where a click on a report's account scrolls to. */
    let listPanel: HTMLElement | undefined = $state();
    /** The list itself, for `showEntry` from the Journal tab. */
    let list: {showEntry: (key: string) => void} | undefined = $state();

    onMount(() => {
        if (window.location.search !== "") Object.assign(params, searchToProjectionParams(window.location.search, startingParams()));
        restored = true;
        // The open file is not part of the main journal, so the layout's
        // journal poll never notices it change. Same cadence, its own check.
        const stopDiskWatch = pollWhileVisible(() => void syncWithDisk(), DISK_POLL_MS);
        return () => {
            stopDiskWatch();
            mirror.stop();
            scenarioStore.stop();
        };
    });

    // Remember a Commodities choice per ledger, as the reports page does: only
    // one made in the control, never one a link carried.
    let rememberedCommodities = untrack(() => settings.reportCommodities.projections);
    function chooseCommodities(choice: CommodityChoice): void {
        params.commodities = choice;
        settings.setReportCommodities("projections", choice);
        rememberedCommodities = settings.reportCommodities.projections;
    }
    // Another ledger's choice when the book changes under the page; a
    // reconnect re-reading the same choice keeps a link's (`followRemembered`).
    // A plain `let` latch: the effect must not depend on it.
    $effect(() => {
        const now = settings.reportCommodities.projections;
        if (now === rememberedCommodities) return;
        const before = rememberedCommodities;
        rememberedCommodities = now;
        params.commodities = followRemembered(
            untrack(() => params.commodities),
            before,
            now
        );
    });

    // Mirror params → URL, debounced, replaceState (no history entries, no loops).
    // Reading `params` before the `restored` guard is deliberate: the effect has
    // to depend on them even on the run where it declines to write.
    const mirror = searchMirror();
    $effect(() => {
        const search = projectionParamsToSearch(params);
        if (!restored) return;
        mirror.write(search);
    });

    // Account names, styles and account classes come from the journal round;
    // the seed and the projection are native. Never a gate — `formatTotals`
    // falls back per commodity.
    loadJournalWhenReady();
    const styles = $derived(journal.reportStyles);
    const declared = $derived(journal.accountClasses);
    const commodity = $derived(journal.dominantCommodity);
    const maxDepth = $derived(journal.accountNames.reduce((max, name) => Math.max(max, name.split(":").length), 1));
    /** The interval/periods/actuals/depth bar: what picking a reading scrolls to the top. */
    let controls: HTMLDivElement | undefined = $state();

    // --- The scenario --------------------------------------------------------

    onServerReady((url) => void start(url));
    const seed = $derived(scenarioStore.seed);
    // Not the seed's own view: a scenario reopened from a file never reads the
    // seed, and gating on it alone left a spinner over the table forever.
    const tableView = $derived(scenarioTableView(scenarioStore.adopted, seed.status, seed.value !== null));

    /**
     * Open the default, else the last-loaded file, else seed — once per page
     * load.
     *
     * The order is load-bearing. The listing comes first because the file
     * controls need it either way, and because it says which file is the
     * default. Then, if a scenario is already on screen, NOTHING happens: this
     * is a tab switch or a reconnect within a session, and reopening would
     * throw away unsaved edits. Then the default and the
     * remembered file are tried in turn; and only if that produces nothing does
     * the journal get read for a seed. Doing it the other way round would show
     * the user an average of their history for a moment before replacing it
     * with the scenario they actually meant.
     */
    async function start(url: string): Promise<void> {
        await fileStore.ensureIndex(url, settings.serverNonce);
        if (scenarioStore.adopted) return;
        const starred = effectiveDefault(fileStore.index.value?.files ?? [])?.id ?? null;
        // A default that cannot be opened says so, and that sentence stays on
        // screen over whatever opens instead.
        let defaultFailure: string | null = null;
        for (const step of openingSteps(starred, settings.lastProjectionId, fileStore.available)) {
            const opened = await openFile(url, step.id, step.source, true);
            if (step.source === "default" && !opened) defaultFailure = fileError;
            if (opened) {
                if (defaultFailure !== null) fileError = defaultFailure;
                return;
            }
        }
        if (defaultFailure !== null) fileError = defaultFailure;
        // At the page's depth: the slider is where a user says how finely they
        // plan, and the seed is where that plan starts. Only where it STARTS —
        // see `canReseed`.
        await scenarioStore.ensureSeeded(url, settings.serverNonce, params.depth);
    }

    /**
     * Load one file into the table. `false` means it could not be opened.
     *
     * `source` is why it is being opened: the default (which is never
     * forgotten — the marker is in the file, and is the user's to clear), or
     * the last file this browser opened, which is.
     *
     * `onMount` is the page's own reopen, not something the user asked for.
     */
    async function openFile(url: string, id: string, source: OpeningSource = "last", onMount = false): Promise<boolean> {
        const outcome = await fileStore.open(url, id);
        if (!outcome.ok) {
            const gone = outcome.failure.kind === "notFound";
            // A remembered id that no longer resolves must not be retried on
            // every mount, which would put a failure on the screen each time the
            // tab is opened.
            if (source === "last" && (gone || outcome.failure.kind === "validation")) fileStore.forget();
            // Nor is reopening one that names no file here (renamed, deleted)
            // an error worth a sentence: nobody asked for it, and the tab seeds.
            if (onMount && source === "last" && gone) return false;
            fileError = source === "default" ? `Your default scenario couldn't be opened: ${outcome.failure.message}` : outcome.failure.message;
            return false;
        }
        fileError = null;
        diskNotice = null;
        scenarioStore.adopt(outcome.file.scenario);
        return true;
    }

    // --- Edits made outside Ledgeline -----------------------------------------

    /** The journal poll's own cadence (`startPolling`). */
    const DISK_POLL_MS = 5_000;

    /**
     * What the last disk check found that the user should hear about: the file
     * changed under unsaved edits, or it can no longer be read. Null otherwise.
     */
    let diskNotice = $state<{kind: "changed"} | {kind: "failed"; message: string} | null>(null);

    /**
     * Pick up an edit made to the open file in another program.
     *
     * With no unsaved work the table simply follows the file — it is adopted
     * like any load, and the projection below it stays on screen, labelled
     * stale, until the recompute lands. With unsaved work NOTHING
     * is replaced: the page says the file moved and offers to reload it, and
     * the held revision stays the old one, so a Save is refused by the engine
     * with a 409 rather than overwriting the other program's edit.
     */
    async function syncWithDisk(): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        const check = await fileStore.checkDisk(url);
        switch (check.kind) {
            case "skipped":
                return;
            case "unchanged":
                diskNotice = null;
                return;
            case "changed":
                if (scenarioStore.dirty) {
                    diskNotice = {kind: "changed"};
                    return;
                }
                fileStore.adopted(check.file);
                scenarioStore.adopt(check.file.scenario);
                diskNotice = null;
                return;
            case "failed":
                // A dropped connection is the app bar's to report, not this
                // file's; what is worth saying is that the FILE is now unreadable
                // or gone, and that the table on screen is untouched by it.
                // A server error carrying the engine's sentence is kind
                // "server", not "network", so it is shown here rather than
                // swallowed with the connection drops.
                if (check.failure.kind === "network" || check.failure.kind === "unavailable") return;
                diskNotice = {kind: "failed", message: check.failure.message};
                return;
        }
    }

    function reloadFromDisk(): void {
        const url = settings.serverUrl;
        const id = fileStore.currentId;
        if (url !== null && id !== null) void openFile(url, id);
    }

    // --- Saving --------------------------------------------------------------

    let saveAsOpen = $state(false);
    /** The engine's own sentence from the last failed load or save, or null. */
    let fileError = $state<string | null>(null);
    const fileIndex = $derived(fileStore.index.value);
    const busy = $derived(fileStore.saving || fileStore.loading || fileStore.settingDefault);
    const starredId = $derived(effectiveDefault(fileIndex?.files ?? [])?.id ?? null);
    const starBlocker = $derived(
        defaultBlocker(fileStore.currentId, fileIndex?.files.find((file) => file.id === fileStore.currentId) ?? null, fileIndex?.editable ?? false)
    );

    // `E`: the open scenario file in the user's own editor. Only a file the
    // index lists, so a seed or an unsaved new scenario has nothing to open.
    // Unsaved edits on screen stay here; the editor shows the file as saved.
    registerKeys({
        id: "projection-editor",
        priority: PRIORITY.page,
        bindings: [
            editorBinding("Projections", () => {
                const id = fileStore.currentId;
                return id !== null && fileIndex?.files.some((file) => file.id === id) === true ? {projection: id} : null;
            }),
        ],
    });

    /**
     * Star the open file, or un-star it. Allowed with unsaved
     * edits: only the marker is written, and the store moves the held revision
     * forward, so the next Save neither loses the star nor is refused.
     */
    async function toggleDefault(): Promise<void> {
        const url = settings.serverUrl;
        const id = fileStore.currentId;
        if (url === null || id === null) return;
        const outcome = await fileStore.setDefault(url, fileStore.currentIsDefault ? null : id);
        fileError = outcome.ok ? null : outcome.failure.message;
    }

    function chooseFile(id: string): void {
        const url = settings.serverUrl;
        if (url !== null) void openFile(url, id);
    }

    /**
     * After a successful write: adopt the engine's echo when nothing was edited
     * while the request was in flight, else keep what is on screen.
     *
     * Adopting makes every layout origin and key fresh — a new rule's
     * `group-1` becomes the file's `rule:K` — so the next save claims each
     * piece by its own origin. With an edit in flight the echo would discard
     * it, so the scenario on screen is kept, still `dirty`: that edit is in no
     * file yet. The engine's content-checked claims keep the next save
     * byte-faithful.
     */
    function saved(file: ScenarioFile, revisionAtSave: number): void {
        if (scenarioStore.revision === revisionAtSave) scenarioStore.adopt(file.scenario);
    }

    async function saveOver(): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        const revisionAtSave = scenarioStore.revision;
        const outcome = await fileStore.save(url, scenarioStore.scenario);
        if (outcome.ok) {
            saved(outcome.file, revisionAtSave);
            fileError = null;
            diskNotice = null;
        } else {
            fileError = outcome.failure.message;
        }
    }

    async function saveAs(id: string, name: string): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        // The NAME is part of the scenario, and the file is named after it — so
        // it is set before the write rather than afterwards, or the file would
        // carry a `; projection:` line the picker does not show.
        scenarioStore.commit({...scenarioStore.scenario, name});
        const revisionAtSave = scenarioStore.revision;
        const outcome = await fileStore.saveAs(url, id, scenarioStore.scenario);
        if (outcome.ok) {
            saved(outcome.file, revisionAtSave);
            saveAsOpen = false;
            fileError = null;
            diskNotice = null;
        } else {
            fileError = outcome.failure.message;
        }
    }

    // --- The projection ------------------------------------------------------

    // Compare vs actuals takes effect only with Actuals > 0.
    const comparing = $derived(compareActive(params));
    const INTERVAL_NAMES: Record<ProjectionParams["interval"], string> = {monthly: "Monthly", quarterly: "Quarterly", yearly: "Yearly"};
    /**
     * The Commodities control's offer: the held income statement's, so the
     * control stays put while a new choice runs, and while the engine refuses
     * one (`choiceOffer`). A book in one commodity is offered nothing and sees
     * no control.
     */
    const commodityOffer = $derived(
        choiceOffer(scenarioStore.projection.value?.incomeStatement.commodities, scenarioStore.projection.status, scenarioStore.projection.error)
    );
    const offeredCommodities = $derived(commodityOffer.offer);
    /** The folded bar's line below `sm`: what the controls are set to. */
    const controlsSummary = $derived(
        [
            INTERVAL_NAMES[params.interval],
            comparing ? "vs actuals" : `${params.count} ${params.count === 1 ? "period" : "periods"}`,
            `${params.lookback} actual`,
            `depth ${params.depth}`,
            ...(offersChoice(offeredCommodities) && !isAsRecorded(params.commodities) ? [choiceLabel(params.commodities, offeredCommodities.present)] : []),
        ].join(" · ")
    );
    /** The first actual day, for the checkbox's hint: off the held projection, omitted before one lands. */
    const compareFromLabel = $derived.by(() => {
        const held = scenarioStore.projection.value;
        const first = held !== null && held.lookback.length > 0 ? held.balanceSheet.columns[0]?.from : undefined;
        return first === undefined ? null : dayLabel(first);
    });

    // The Accounts and Journal readings ride on the run only while their tab
    // is open: no other tab shows them, and every edit re-runs the projection.
    const projectionWindow = $derived<ProjectionWindow>({
        interval: params.interval,
        count: params.count,
        lookback: params.lookback,
        depth: params.depth,
        accounts: params.tab === "accounts" ? {empty: params.empty} : null,
        journal: params.tab === "journal",
        // Compare vs actuals. The backtest runs only while the box is ticked
        // and there is an actual period to compare.
        compare: comparing,
        commodities: commodityQuery(params.commodities),
    });
    // `journal.changes`: projections start from the journal's balances, so a
    // refresh or a change on disk recomputes them.
    const loadKey = $derived({
        url: settings.serverUrl,
        nonce: settings.serverNonce,
        changes: journal.changes,
        revision: scenarioStore.revision,
        window: projectionWindow,
    });
    $effect(() => {
        const {url, window: w} = loadKey;
        // `revision` is read through `loadKey`, so an edit re-runs this effect —
        // which is the whole recompute trigger. The store debounces from here.
        if (url !== null) scenarioStore.schedule(url, w);
    });

    const projection = $derived(scenarioStore.projection);

    /**
     * The held projection, IF it answers the table and the controls now on
     * screen (FE-1).
     */
    const current = $derived.by(() => {
        const q = projection.query;
        const value = projection.value;
        if (q === null || value === null) return null;
        return sameProjectionQuery(q, {...projectionWindow, revision: scenarioStore.revision}) ? value : null;
    });

    /**
     * A STALE projection is kept on screen and LABELLED, rather than replaced
     * by a spinner.
     *
     * This is a deliberate departure from the reports tabs, which pass
     * `matchesRequest: false` and go back to loading. There, a held payload
     * answers a DIFFERENT report and showing it under the new one's label was
     * FE-1. Here every payload answers the same three questions about the same
     * scenario, one edit older — and an edit happens on every keystroke, so
     * blanking the charts each time would make the tab unreadable exactly while
     * it is being used. So the last good answer stays, dimmed, under a chip that
     * says it is being recomputed. `current` is still what the page trusts
     * anywhere a claim is made about the CURRENT scenario (the start date above,
     * and the warnings).
     */
    const stale = $derived(current === null && projection.value !== null);
    const projectionView = $derived(dataView(projection.status, projection.value !== null));

    /**
     * The date "Add a step" opens on: the middle of the projected window.
     *
     * A step wants to be somewhere a reader can see its effect, and the middle
     * of the chart is that. Before a projection has landed there is no window to
     * take a middle of, so it falls back to today — which the user then edits,
     * as they would either way.
     */
    const stepDate = $derived.by(() => {
        const buckets = projection.value?.buckets ?? [];
        return buckets.length === 0 ? today() : bucketStart(buckets[Math.floor(buckets.length / 2)]);
    });

    // Compare vs actuals appends the comparison's lines, prefixed "Comparison:".
    const warnings = $derived([...(current?.warnings ?? []), ...(comparing && current?.compare != null ? comparisonWarnings(current.compare) : [])]);
    /** The grey seed note under the controls while comparing; null otherwise. */
    const compareNote = $derived(comparing && current?.compare != null ? seedNote(scenarioStore.scenario) : null);

    /**
     * The journal's own balance per asset row, for the table's Balance column.
     *
     * Off `projection.value` — the LAST GOOD answer — and deliberately not off
     * `current`. Everywhere else on this page that rule is the other way round,
     * because a held payload makes a claim about a scenario that has since
     * changed. This one does not: it is a fact about the journal as of today,
     * and the journal does not change between two keystrokes. Keying it to
     * `current` would blank the column on every letter typed anywhere in the
     * table. What CAN go stale is which account a row names, and
     * `journalBalanceFor` refuses an entry whose account no longer matches.
     */
    const assetBalances = $derived(assetRowsByGroup(projection.value));
    /**
     * The engine's inferred counter, gains and cash accounts, greyed in the
     * table — off the last good answer for `assetBalances`' reason. A row whose
     * rule was just split has no entry until the next answer lands, and shows
     * "default" meanwhile rather than another rule's account.
     */
    const forecastDefaults = $derived(projection.value?.defaults ?? null);
    /**
     * The last good answer, if it was run on the scenario now on screen
     * (`scenarioStore.adoptedProjection`). The verdicts and the rates are read
     * off it rather than off `projection.value`, because they name rules by
     * positional key: an answer about the file open before would put its
     * `rule:3`'s pill or `≈ …/mo` on this file's `rule:3` until the next run
     * lands, or for good if that run fails.
     */
    const sameScenario = $derived(scenarioStore.adoptedProjection);
    /**
     * The engine's verdicts against recent history, off the last good answer
     * for the same reason: keyed to `current`, every pill would blink out on
     * each keystroke and back a moment later. A fix shows when its run lands.
     */
    const unusual = $derived(sameScenario?.unusual ?? []);
    /** Each recurring line's rate, off the last good answer for the same reason. */
    const rates = $derived(sameScenario?.rates ?? []);
    /** The flagged rules still in the scenario: a deleted rule's verdict waits for the next run. */
    const unusualRules = $derived.by(() => {
        const groups = new Set(scenarioStore.scenario.lines.map((line) => line.group));
        return new Set(unusual.flatMap((verdict) => verdict.groups).filter((group) => groups.has(group)));
    });

    /**
     * Who the row keys (j/k, g g, G, Enter, Escape) go to: the statement in the
     * reading above, or the scenario list below. Both register them at the same
     * priority, so without this the one mounted last won, and that was the
     * statement: Enter on a statement row moved to the list, and the next `j`
     * moved the statement's hidden cursor and scrolled the page back up.
     * Showing an account or an entry, or clicking or tabbing into the list,
     * hands the keys to the list; picking a reading, or clicking or tabbing
     * into one, hands them back. A reading with no rows of its own (the runway,
     * the charts) never takes them.
     */
    let keysTo = $state<"readings" | "list">("readings");
    const readingKeys = (): boolean => keysTo === "readings";
    let readingsPanel: HTMLElement | undefined = $state();

    // Picking a reading, by its tab or a digit, hands the row keys back to it.
    $effect(() => {
        void params.tab;
        keysTo = "readings";
    });

    // Listened for on the two halves rather than set by their handlers: a click
    // or a Tab anywhere inside one says where the reader is working.
    $effect(() => {
        const halves: [HTMLElement | undefined, "readings" | "list"][] = [
            [readingsPanel, "readings"],
            [listPanel, "list"],
        ];
        const off = halves.flatMap(([element, to]) => {
            if (element === undefined) return [];
            const take = (): void => {
                keysTo = to;
            };
            element.addEventListener("pointerdown", take);
            element.addEventListener("focusin", take);
            return [
                () => {
                    element.removeEventListener("pointerdown", take);
                    element.removeEventListener("focusin", take);
                },
            ];
        });
        return () => off.forEach((remove) => remove());
    });

    /** Bring the list into view (under the pinned header) once a filter change has drawn it. */
    function revealList(): void {
        void tick().then(() => listPanel?.scrollIntoView({block: "start", behavior: "smooth"}));
    }

    /** A report's account, clicked: every entry that posts to it, whatever the chip was. */
    function showAccount(account: string): void {
        listAccounts = new Set([account]);
        params.show = "all";
        keysTo = "list";
        revealList();
    }

    /** A generated transaction's origin, clicked: its entry, under the cursor. */
    function showEntry(key: string): void {
        keysTo = "list";
        list?.showEntry(key);
    }

    function showUnusual(): void {
        listAccounts = new Set();
        params.show = "unusual";
        keysTo = "list";
        revealList();
    }

    function setCount(value: string): void {
        const n = Number(value);
        if (Number.isInteger(n)) params.count = Math.min(MAX_COUNT, Math.max(1, n));
    }

    function setLookback(value: string): void {
        const n = Number(value);
        if (Number.isInteger(n)) params.lookback = Math.min(MAX_COUNT, Math.max(0, n));
    }

    function retry(): void {
        const url = settings.serverUrl;
        if (url !== null) void scenarioStore.runNow(url, projectionWindow);
    }

    function retrySeed(): void {
        const url = settings.serverUrl;
        if (url !== null) void scenarioStore.reseed(url, params.depth);
    }

    /**
     * Whether to offer "Re-seed at depth N".
     *
     * The seed is a STARTING POINT, so moving the depth slider never re-seeds
     * by itself: once rows exist they sit at whatever level the user put them,
     * leaves beside parents, and the slider only changes how the statements
     * below roll them up. But a user who has not touched the seed yet and moves
     * the slider is very likely asking for a finer (or coarser) start, so it is
     * offered — only then. Never over an edit, and never over a file, both of
     * which it would silently discard.
     */
    const canReseed = $derived(
        scenarioStore.seedDepth !== null && !scenarioStore.dirty && fileStore.currentId === null && scenarioStore.seedDepth !== params.depth
    );
</script>

<svelte:head><title>Ledgeline — Projections</title></svelte:head>

<div class="flex flex-col gap-6">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
        <h1 class="text-lg font-semibold">Projections</h1>
        {#if current !== null}
            <p class="text-sm text-muted">
                Actuals run to the last complete period; the first projected period starts {current.actualsEnd}.
            </p>
        {/if}
    </div>

    <!-- Which file this scenario came from, and where it goes. Absent on an
         older engine, which still seeds and projects. -->
    {#if fileStore.available && fileIndex !== null}
        <ScenarioFileBar
            files={fileIndex.files}
            currentId={fileStore.currentId}
            canSave={fileStore.canSave}
            dirty={scenarioStore.dirty}
            editable={fileIndex.editable}
            {busy}
            truncated={fileIndex.truncated}
            onOpen={chooseFile}
            onSave={() => void saveOver()}
            onSaveAs={() => {
                fileError = null;
                saveAsOpen = true;
            }}
            defaultSupported={fileIndex.defaultSupported}
            defaultId={starredId}
            isDefault={fileStore.currentIsDefault}
            defaultBlocker={starBlocker}
            defaultWarning={defaultConflict(fileIndex)}
            onToggleDefault={() => void toggleDefault()}
        />
    {/if}

    {#if fileError !== null && !saveAsOpen}
        <div class="alert items-start rounded-box px-3 py-2 text-sm alert-error" role="alert" data-testid="projection-file-error">{fileError}</div>
    {/if}

    <!-- The open file was changed by another program. Never resolved by
         replacing unsaved work: the user chooses. -->
    {#if diskNotice !== null}
        <div class="alert flex flex-col items-start gap-2 rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="projection-disk-notice">
            {#if diskNotice.kind === "changed"}
                <span>
                    This scenario's file was changed outside Ledgeline since you opened it. Your edits here are not saved, and Save will refuse to overwrite the
                    other change — reload the file to see it (discarding your edits), or use Save as to keep yours in a new file.
                </span>
                <button type="button" class="btn btn-sm" disabled={busy} onclick={reloadFromDisk} data-testid="projection-disk-reload">Reload from disk</button>
            {:else}
                <span>The scenario's file could not be re-read, so the table shows it as it was: {diskNotice.message}</span>
            {/if}
        </div>
    {/if}

    <!-- Picking a reading scrolls THIS bar to the top of the window (under the
         pinned header), so interval and depth stay in view above the strip.
         Below `sm` it folds behind a line saying what it is set to; the
         wrapper is the scroll target, since the folded panel has no box. -->
    <div bind:this={controls} class="flex flex-col gap-2">
        <FoldedControls
            id="projection-controls"
            summary={controlsSummary}
            testid="projection-controls"
            bind:open={unfolded}
            class="flex-wrap items-end gap-x-4 gap-y-2 rounded-box bg-base-200 px-3 py-2"
        >
            <label class="form-control">
                <span class="label-text mb-1 block text-xs text-muted">Interval</span>
                <select class="select w-32 select-sm" bind:value={params.interval} aria-label="Interval">
                    <option value="monthly">Monthly</option>
                    <option value="quarterly">Quarterly</option>
                    <option value="yearly">Yearly</option>
                </select>
            </label>
            <label class="form-control {comparing ? 'opacity-50' : ''}" title={comparing ? "Not used while comparing" : undefined}>
                <span class="label-text mb-1 block text-xs text-muted">Periods</span>
                <input
                    type="number"
                    aria-disabled={comparing}
                    class="input w-20 input-sm"
                    min="1"
                    max={MAX_COUNT}
                    value={params.count}
                    onchange={(e) => setCount(e.currentTarget.value)}
                    aria-label="Number of periods"
                />
            </label>
            <!-- How many full ACTUAL periods the statements show before the
             forecast. Zero is allowed: forecast only. -->
            <label class="form-control">
                <span class="label-text mb-1 block text-xs text-muted">Actuals</span>
                <input
                    type="number"
                    class="input w-20 input-sm"
                    min="0"
                    max={MAX_COUNT}
                    value={params.lookback}
                    onchange={(e) => setLookback(e.currentTarget.value)}
                    aria-label="Actual periods before the projection"
                />
            </label>
            <!-- Compare vs actuals, for every reading at once:
             the window, the anchor and the run are shared. -->
            <div class="flex flex-col gap-0.5 self-end">
                <label class="label cursor-pointer gap-2 text-sm">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-sm"
                        bind:checked={params.compare}
                        disabled={params.lookback === 0}
                        aria-describedby="projection-compare-hint"
                        data-testid="projection-compare"
                    />
                    Compare vs actuals
                </label>
                <span id="projection-compare-hint" class="text-xs text-muted" data-testid="projection-compare-hint">
                    {#if params.lookback === 0}
                        Set Actuals to 1 or more to compare
                    {:else if compareFromLabel !== null}
                        Re-runs this scenario from {compareFromLabel} and sets it beside what happened
                    {/if}
                </span>
            </div>
            <!-- Keyed on maxDepth for the reason the reports bar keys it: the slider
             can mount while accounts are still loading (max=1), and the browser
             clamps the input's value to that max without updating bound state. -->
            {#key maxDepth}
                <DepthSlider bind:depth={params.depth} max={maxDepth} />
            {/key}
            <!-- What the income statement keeps and shows them in; Show in values
                 the balance sheet and cash in that commodity too. Shown only
                 when the books hold two commodities or more, or the choice
                 already narrows or converts something. `m`, since `c`
                 duplicates a scenario entry on this page. -->
            {#if showsChoice(offeredCommodities, params.commodities)}
                <div class="form-control min-w-0">
                    <span class="label-text mb-1 block text-xs text-muted" aria-hidden="true">Commodities</span>
                    <CommoditiesControl
                        offer={offeredCommodities}
                        choice={params.commodities}
                        onChoose={chooseCommodities}
                        openKey="m"
                        keyGroup="Projections"
                        onReveal={() => (unfolded = true)}
                        testid="projection-commodities"
                        refusal={commodityOffer.refusal}
                    />
                </div>
            {/if}
            {#if canReseed}
                <div class="flex items-center gap-2 text-xs text-muted" data-testid="projection-reseed">
                    <span>The starting rows were seeded at depth {scenarioStore.seedDepth}.</span>
                    <button type="button" class="btn btn-outline btn-xs" onclick={retrySeed}>Re-seed at depth {params.depth}</button>
                </div>
            {/if}
        </FoldedControls>
        <ChoiceNotKept />
    </div>

    {#if compareNote !== null}
        <p class="-mt-4 px-3 text-xs text-muted" data-testid="projection-compare-note">{compareNote}</p>
    {/if}

    {#if warnings.length > 0}
        <!-- Never silent: a line the projection could not enumerate says so here
             rather than contributing a quiet zero. -->
        <div class="alert items-start rounded-box px-3 py-2 text-sm alert-warning" role="alert" data-testid="projection-warnings">
            <ul class="list-inside list-disc">
                {#each warnings as warning (warning)}
                    <li>{warning}</li>
                {/each}
            </ul>
        </div>
    {/if}

    {#if unusualRules.size > 0}
        <!-- The engine's verdicts, summed up where a reader looking for a wrong
             number starts: above the statements. Each account once, with its
             pill's words; the pills themselves are on the entries below. -->
        {@const shown = noticeVerdicts(unusual, unusualRules)}
        <div
            class="alert flex flex-wrap items-center gap-x-3 gap-y-1 rounded-box px-3 py-2 text-sm alert-warning"
            role="status"
            data-testid="projection-unusual"
        >
            <span class="grow">
                {unusualRules.size === 1 ? "1 rule looks" : `${unusualRules.size} rules look`} out of line with
                {shown[0].months === 1 ? "the last month" : `the last ${shown[0].months} months`}:
                {#each shown.slice(0, 3) as verdict, at (`${verdict.account}|${verdict.commodity}`)}
                    {#if at > 0},
                    {/if}<span class="font-mono">{verdict.account}</span> ({unusualLabel(verdict)}){/each}{shown.length > 3
                    ? `, and ${shown.length - 3} more`
                    : ""}.
            </span>
            <button type="button" class="btn btn-sm" onclick={showUnusual} data-testid="projection-unusual-show">
                {unusualRules.size === 1 ? "Show it" : "Show them"}
            </button>
        </div>
    {/if}

    <div class="flex flex-col gap-2">
        <!-- Always one line tall, text or not. Picking a reading scrolls the
             controls bar above to the top of the window, and when this line
             came and went with the run (every switch into or out of
             Accounts/Journal starts one) it moved the strip below by its height
             plus the gap, so the reading jumped a line under the reader. A live
             region that is always present is also the one screen readers
             announce. -->
        <p class="min-h-4 text-xs text-muted" role="status" aria-live="polite" data-testid="projection-stale">
            {stale ? "Recomputing for your latest edit…" : ""}
        </p>
        <div bind:this={readingsPanel} class={stale ? "opacity-60" : ""} aria-busy={stale}>
            <AsyncSection
                view={projectionView}
                value={projection.value}
                error={projection.error}
                testid="projection-error"
                label="the projection"
                loadingLabel="Projecting"
                onRetry={retry}
            >
                {#snippet children(held)}
                    <ProjectionReports
                        bind:tab={params.tab}
                        bind:emptyAccounts={params.empty}
                        bind:accountFilter
                        bind:accountsCollapsed
                        projection={held}
                        interval={params.interval}
                        {styles}
                        fallbackCommodity={commodity}
                        scenarioName={scenarioStore.scenario.name}
                        scrollTarget={controls}
                        {comparing}
                        commoditiesNote={choiceNote(params.commodities)}
                        onAccount={showAccount}
                        onOrigin={showEntry}
                        keysOn={readingKeys}
                    />
                {/snippet}
            </AsyncSection>
        </div>
    </div>

    <div class="divider my-0"></div>

    <section bind:this={listPanel} class="flex scroll-mt-14 flex-col gap-3" aria-labelledby="projection-list-heading" data-testid="projection-list-section">
        <h2 id="projection-list-heading" class="text-base font-semibold">Scenario entries</h2>
        <!-- The what-if, below what it adds up to. Seeded once from the journal:
             the budget's own `~` rules, plus one monthly line per category the
             budget does not mention. -->
        <AsyncSection
            view={tableView}
            value={scenarioStore.adopted ? scenarioStore.scenario : seed.value}
            error={seed.error}
            testid="projections-seed-error"
            label="a starting scenario"
            loadingLabel="Loading a starting scenario"
            onRetry={retrySeed}
        >
            <!-- Implicit children: the list renders the STORE's scenario, not the
                 seed payload. The seed is adopted once, cloned into `$state`, and
                 then edited — so the held payload is the thing that gates this
                 section, never the thing it draws. -->
            <ScenarioList
                bind:this={list}
                scenario={scenarioStore.scenario}
                accountNames={journal.openAccountNames}
                {declared}
                {commodity}
                {stepDate}
                {assetBalances}
                defaults={forecastDefaults}
                {styles}
                seeded={scenarioStore.seedDepth !== null && fileStore.currentId === null}
                readOnly={fileStore.currentId !== null && !fileStore.canSave}
                bind:filter={params.show}
                bind:accounts={listAccounts}
                {unusual}
                {rates}
                onCommit={(next) => scenarioStore.commit(next)}
            />
        </AsyncSection>
    </section>
</div>

{#if saveAsOpen && fileIndex !== null}
    <SaveScenarioDialog
        name={scenarioStore.scenario.name}
        directories={fileIndex.directories}
        files={fileIndex.files}
        saving={fileStore.saving}
        error={fileError}
        onSave={(id, name) => void saveAs(id, name)}
        onCancel={() => (saveAsOpen = false)}
    />
{/if}
