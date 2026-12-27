// The SPA's state: the open folder, the report shown, its frame, and the
// overlays. Pages and components read it; the actions they provide call it.
import {tick} from "svelte";
import {
    ensureSession,
    exportPdf,
    fetchCapabilities,
    NO_CAPABILITIES,
    type Capabilities,
    fetchFolder,
    fetchLastReport,
    fetchReport,
    openFolder,
    openSample,
    renderAll,
    renderBlock,
    saveWorkbook,
    setLastReport,
    setView,
    UnavailableError,
} from "./api.js";
import {addRecent} from "./chooser.js";
import {localTimestamp} from "./dates.js";
import {blockSheets, coverSheet, workbookName} from "./excel.js";
import {claimedKeys, keyEventFrom, postToFrame} from "./frame.js";
import type {Insets} from "./native/insets.js";
import {frameMessage, type BlockMove, type MarkRef, type ScrollAction, type SlidesAction} from "./protocol.js";
import {neighbour} from "./tree.js";
import type {BlockResult, Folder, ReportDetail, ReportSummary, View} from "./types.js";
import {nextView} from "./views.js";

export const APP_NAME = "Ledgeline Reporter";

/** How long a block written by the editor waits for the frame to reload and take its focus. */
const FOCUS_AFTER_RELOAD_MS = 10_000;

export interface Notice {
    kind: "info" | "error";
    text: string;
}

export class ReporterApp {
    folder = $state<Folder | null>(null);
    folderError = $state<string | null>(null);
    /** The report shown (root-relative path), or null. */
    path = $state<string | null>(null);
    detail = $state<ReportDetail | null>(null);
    detailError = $state<string | null>(null);
    /** Bumped to reload the frame (a view change re-renders the page). */
    frameNonce = $state(0);
    focusedBlock = $state<string | null>(null);
    expand = $state<{id: string; mark?: MarkRef} | null>(null);
    expanded = $state<BlockResult | null>(null);
    expandError = $state<string | null>(null);
    chooserOpen = $state(false);
    paletteOpen = $state(false);
    /** MERGE SEAM (samples): the Open sample… dialog. */
    sampleOpen = $state(false);
    // MERGE SEAM (shell): Settings is a page now; this stays false
    // and is kept only for the overlay checks that still read it.
    settingsOpen = $state(false);
    exportMenuOpen = $state(false);
    /** The Reports bar's Blocks menu (Layout, Add block, Edit each block). */
    blocksMenuOpen = $state(false);
    recents = $state<string[]>([]);
    /** What the server can do; PDF and the folder dialog hide without it. */
    capabilities = $state<Capabilities>(NO_CAPABILITIES);
    notice = $state<Notice | null>(null);
    busy = $state<string | null>(null);
    /** The frame's window, once its widget said `ready`. */
    frame: HTMLIFrameElement | null = null;
    // MERGE SEAM (editor): the block editor's hooks (lib/editor). It opens a
    // block's editor for the widget's Edit button; a block to focus once the
    // page reloads after a write; open the first block's editor once a new
    // report (a gallery copy) has loaded.
    editHook: ((id: string | null) => void) | null = null;
    /** The editor's block move (alt+↑/↓), for the block's hover arrows. */
    moveHook: ((direction: "up" | "down") => void) | null = null;
    /** A tap on an empty part of the report (the iOS app shows its controls). */
    tapHook: (() => void) | null = null;
    /** A block to focus when the frame next reports ready or settled, and
     *  the report it is in: dropped when another report is shown, or after
     *  {@link FOCUS_AFTER_RELOAD_MS} (a later reload must not steal focus). */
    #focusAfterReload: {path: string | null; id: string} | null = null;
    #focusAfterReloadTimer: ReturnType<typeof setTimeout> | undefined;
    // MERGE SEAM (authoring): whether the last input was the keyboard:
    // a block the SPA focuses shows its ring only then.
    navigatingByKeys = false;
    /** The report just created whose first block's editor opens once it
     *  loads (null: none). Only that report's load uses it. */
    editAfterLoad: string | null = null;
    #navigate: (path: string | null) => void = () => {};

    get reports(): ReportSummary[] {
        return this.folder?.open === true ? this.folder.reports : [];
    }

    get current(): ReportSummary | null {
        return this.reports.find((r) => r.path === this.path) ?? null;
    }

    /** The layout hands in how to change the URL (`?report=`). */
    setNavigator(navigate: (path: string | null) => void): void {
        this.#navigate = navigate;
    }

    say(text: string, kind: Notice["kind"] = "info"): void {
        this.notice = {kind, text};
    }

    async loadCapabilities(): Promise<void> {
        try {
            this.capabilities = await fetchCapabilities();
        } catch (error) {
            console.warn("version:", error);
        }
    }

    async loadFolder(): Promise<void> {
        try {
            this.folder = await fetchFolder();
            this.folderError = null;
            // A report opened before the folder was known.
            if (this.path !== null) this.#rememberReport(this.path);
        } catch (error) {
            this.folderError = message(error);
        }
    }

    /** Show `path` (from the URL). */
    async select(path: string | null): Promise<void> {
        if (path === this.path && (path === null || this.detail?.path === path)) return;
        if (path !== this.path) this.#clearFocusAfterReload();
        this.path = path;
        this.detail = null;
        this.detailError = null;
        this.focusedBlock = null;
        if (path === null) return;
        this.recents = addRecent(this.recents, path);
        this.#rememberReport(path);
        await this.loadDetail();
    }

    // ---- The last viewed report, reopened with its folder ------------------------------

    /** The folder and report saved last (so each is saved once). */
    #remembered: string | null = null;

    /** `path` is the report to reopen with the open folder: the app's own state on this machine, never the folder's. */
    #rememberReport(path: string): void {
        const folder = this.folder;
        if (folder?.open !== true) return;
        const key = `${folder.root}\n${path}`;
        if (this.#remembered === key) return;
        this.#remembered = key;
        void setLastReport(path).catch((error: unknown) => console.warn("last report:", error));
    }

    /** The folder (by root) whose last report was already looked for. */
    #restoredFor: string | null = null;

    /** Once per folder opened: the report viewed last in it, when it is still one of its reports; else null. */
    async lastReportToRestore(): Promise<string | null> {
        const folder = this.folder;
        if (folder?.open !== true || this.#restoredFor === folder.root) return null;
        this.#restoredFor = folder.root;
        try {
            const last = await fetchLastReport();
            return last !== null && folder.reports.some((r) => r.path === last) ? last : null;
        } catch {
            return null;
        }
    }

    async loadDetail(): Promise<void> {
        const path = this.path;
        if (path === null) return;
        try {
            await ensureSession();
            const detail = await fetchReport(path);
            if (this.path === path) {
                this.detail = detail;
                this.detailError = null;
            }
            if (this.path === path && this.editAfterLoad === path) {
                this.editAfterLoad = null;
                this.editHook?.(detail.blocks[0]?.id ?? null);
            }
        } catch (error) {
            if (this.path === path) this.detailError = message(error);
        }
    }

    open(path: string | null): void {
        this.chooserOpen = false;
        this.#navigate(path);
    }

    step(delta: number): void {
        const next = neighbour(this.reports, this.path, delta);
        if (next !== null) this.open(next.path);
    }

    // ---- frame ----

    attachFrame(frame: HTMLIFrameElement | null): void {
        this.frame = frame;
    }

    /** What the report keeps clear of the screen's edges; null outside the iOS app. */
    #insets: Insets | null = null;

    setInsets(insets: Insets): void {
        this.#insets = insets;
        this.#postInsets();
    }

    #postInsets(): void {
        if (this.#insets !== null) postToFrame(this.frame, {lr: 1, type: "insets", ...this.#insets});
    }

    scroll(action: ScrollAction): void {
        postToFrame(this.frame, {lr: 1, type: "scroll", action});
    }

    moveBlock(move: BlockMove): void {
        postToFrame(this.frame, {lr: 1, type: "block", move});
    }

    /** Play or pause the slides in the frame (its widget runs the deck). */
    slides(action: SlidesAction): void {
        postToFrame(this.frame, {lr: 1, type: "slides", action});
    }

    /** Messages from the widget; `handleKey` is the keymap's entry point. */
    onFrameMessage(event: MessageEvent, handleKey: (event: KeyboardEvent) => void): void {
        if (event.origin !== window.location.origin || this.frame === null || event.source !== this.frame.contentWindow) return;
        const msg = frameMessage(event.data);
        if (msg === null) return;
        switch (msg.type) {
            case "ready": {
                postToFrame(this.frame, {lr: 1, type: "claim", keys: claimedKeys()});
                this.#postInsets();
                const pending = this.#pendingFocus();
                if (pending !== null && msg.blocks.some((b) => b.id === pending)) {
                    postToFrame(this.frame, {lr: 1, type: "focus-block", id: pending, keys: this.navigatingByKeys});
                    this.#clearFocusAfterReload();
                }
                break;
            }
            case "key":
                this.navigatingByKeys = true; // MERGE SEAM (authoring)
                handleKey(keyEventFrom(msg));
                // A dialog the key opened (help, palette, chooser, settings)
                // takes the keys from here: focus leaves the frame, or Escape
                // would go to the page and the dialog could not be closed.
                void tick().then(focusOpenDialog);
                break;
            case "expand":
                void this.openExpand(msg.id, msg.mark);
                break;
            case "focus":
                this.focusedBlock = msg.id;
                break;
            case "edit":
                this.focusedBlock = msg.id;
                this.editHook?.(msg.id);
                break;
            case "move":
                this.focusedBlock = msg.id;
                this.moveHook?.(msg.direction);
                break;
            case "tap":
                this.tapHook?.();
                break;
            case "settled": {
                // A write the page re-rendered in place (no reload, so no
                // `ready`): focus the block now, with the input that made it.
                const pending = this.#pendingFocus();
                if (pending !== null) {
                    postToFrame(this.frame, {lr: 1, type: "focus-block", id: pending, keys: this.navigatingByKeys});
                    this.#clearFocusAfterReload();
                }
                break;
            }
        }
    }

    /** A change on disk: re-read what is shown, and tell the frame. */
    onChange(paths: string[]): void {
        const all = paths.length === 0;
        if (all || paths.some((p) => /\.(md|markdown)$/i.test(p))) void this.loadFolder();
        if (all || (this.path !== null && paths.includes(this.path))) void this.loadDetail();
        postToFrame(this.frame, {lr: 1, type: "changed", paths});
        if (this.expand !== null) void this.openExpand(this.expand.id, this.expand.mark);
    }

    /** Focus block `id` when the frame next says it is ready (after a write reloads it). */
    focusAfterReload(id: string): void {
        this.#clearFocusAfterReload();
        this.#focusAfterReload = {path: this.path, id};
        this.#focusAfterReloadTimer = setTimeout(() => this.#clearFocusAfterReload(), FOCUS_AFTER_RELOAD_MS);
        this.focusedBlock = id;
    }

    /** The block waiting for focus, if it is in the report shown. */
    #pendingFocus(): string | null {
        const pending = this.#focusAfterReload;
        return pending !== null && pending.path === this.path ? pending.id : null;
    }

    #clearFocusAfterReload(): void {
        clearTimeout(this.#focusAfterReloadTimer);
        this.#focusAfterReload = null;
    }

    // ---- views ----

    get view(): View {
        return this.detail?.view ?? this.current?.view ?? "document";
    }

    /** Numbers the view changes: only the latest one, on the report still shown, redraws it. */
    #viewSeq = 0;

    async showView(view: View): Promise<void> {
        const path = this.path;
        if (path === null) return;
        const seq = ++this.#viewSeq;
        try {
            await setView(path, view === this.detail?.defaultView ? null : view);
            if (seq !== this.#viewSeq || this.path !== path) return;
            if (this.detail !== null) this.detail = {...this.detail, view};
            this.frameNonce += 1;
        } catch (error) {
            this.say(`The view didn't change: ${message(error)}`, "error");
        }
    }

    cycleView(): void {
        void this.showView(nextView(this.view));
    }

    // ---- blocks ----

    blockInfo(id: string | null): ReportDetail["blocks"][number] | null {
        return id === null ? null : (this.detail?.blocks.find((b) => b.id === id) ?? null);
    }

    /** Numbers the sheet's renders: only the latest one's reply is shown. */
    #expandSeq = 0;

    async openExpand(id: string, mark?: MarkRef): Promise<void> {
        const path = this.path;
        if (path === null) return;
        const seq = ++this.#expandSeq;
        // Another block: don't show the last one's result while this renders.
        if (this.expand?.id !== id) this.expanded = null;
        this.expand = {id, mark};
        this.expandError = null;
        // A reply counts only if it is the latest render, for the block (and
        // report) the sheet still shows: a closed or re-aimed sheet drops it.
        const current = (): boolean => seq === this.#expandSeq && this.expand?.id === id && this.path === path;
        try {
            // MERGE SEAM (authoring): the sheet fills the window.
            const result = await renderBlock(path, id, Math.max(640, Math.round(window.innerWidth - 64)));
            if (current()) this.expanded = result;
        } catch (error) {
            if (current()) this.expandError = message(error);
        }
    }

    closeExpand(): void {
        this.#expandSeq++;
        this.expand = null;
        this.expanded = null;
        this.expandError = null;
    }

    /** The block `y` copies from: the expanded one while the sheet is open (null while it renders), else the focused one. */
    get commandBlock(): {command: string | null; native: boolean} | null {
        if (this.expand !== null) return this.expanded === null ? null : {command: this.expanded.command, native: this.expanded.native};
        return this.blockInfo(this.focusedBlock);
    }

    async copyCommand(block = this.commandBlock): Promise<void> {
        if (block === null) return;
        if (block.native || block.command === null) {
            this.say("This block is computed by Reporter: there is no hledger command to copy.");
            return;
        }
        try {
            await navigator.clipboard.writeText(block.command);
            this.say("Copied the hledger command.");
        } catch (error) {
            this.say(`Couldn't copy: ${message(error)}`, "error");
        }
    }

    // ---- folder, export ----

    async openFolder(): Promise<void> {
        try {
            const folder = await openFolder();
            if (folder === null) return;
            this.folder = folder;
            this.#remembered = null;
            this.open(null);
        } catch (error) {
            this.say(error instanceof UnavailableError ? "Open folder needs the desktop app." : `The folder didn't open: ${message(error)}`, "error");
        }
    }

    // MERGE SEAM (samples): Open sample… writes a sample folder as of today
    // and opens it on its own first report.
    async openSample(id: string, opens: string): Promise<void> {
        this.sampleOpen = false;
        this.busy = "Writing the sample…";
        try {
            this.folder = await openSample(id);
            this.#remembered = null;
            this.open(opens);
        } catch (error) {
            this.say(`The sample didn't open: ${message(error)}`, "error");
        } finally {
            this.busy = null;
        }
    }

    /** An export is under way: a second click must not start another. */
    #exporting = false;

    async exportPdf(): Promise<void> {
        const path = this.path;
        if (path === null || this.#exporting) return;
        this.#exporting = true;
        this.exportMenuOpen = false;
        this.busy = "Exporting PDF…";
        try {
            const outcome = await exportPdf(path);
            if ("saved" in outcome) this.say(`Saved ${outcome.saved}`);
        } catch (error) {
            this.say(error instanceof UnavailableError ? "PDF export needs the desktop app." : `The PDF wasn't exported: ${message(error)}`, "error");
        } finally {
            this.#exporting = false;
            this.busy = null;
        }
    }

    async exportXlsx(exported: () => string = localTimestamp): Promise<void> {
        const path = this.path;
        if (path === null || this.#exporting) return;
        this.#exporting = true;
        this.exportMenuOpen = false;
        this.busy = "Exporting Excel…";
        try {
            const rendered = await renderAll(path);
            const sheets = blockSheets(rendered.blocks);
            const {buildTablesWorkbook, exportTablesXlsx} = await import("#ui/export/xlsx.js");
            const cover = coverSheet(rendered, this.detail?.journals ?? [], exported());
            // MERGE SEAM (authoring): the desktop saves it where PDF goes
            // (the last export folder, else the books folder), not Downloads.
            if (this.capabilities.dialogs || this.capabilities.share) {
                const workbook = await buildTablesWorkbook(cover, sheets);
                const outcome = await saveWorkbook(workbookName(path), (await workbook.xlsx.writeBuffer()) as ArrayBuffer);
                if ("saved" in outcome) this.say(`Saved ${outcome.saved}`);
                return;
            }
            await exportTablesXlsx(cover, sheets, workbookName(path));
        } catch (error) {
            this.say(`The workbook wasn't exported: ${message(error)}`, "error");
        } finally {
            this.#exporting = false;
            this.busy = null;
        }
    }
}

function message(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

export const app = new ReporterApp();

/** Focus the open modal dialog in this document (its autofocus field, else its first control), unless focus is already in it. */
function focusOpenDialog(): void {
    const dialog = document.querySelector<HTMLElement>('[aria-modal="true"]');
    if (dialog === null || dialog.contains(document.activeElement)) return;
    const target = dialog.querySelector<HTMLElement>("[autofocus], input, button, [tabindex]:not([tabindex='-1'])") ?? dialog;
    // The frame holds the focus: the window takes it back first.
    window.focus();
    target.focus();
}
