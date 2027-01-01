// The block editor's state: the Edit drawer's draft, the
// report source view, the add-block and new-report dialogs, and the block
// actions (move, delete, duplicate, refresh snapshots). Every write goes
// through the server's Revision check; the watcher's `changed` event then
// reloads the report as for any other edit.
import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
import {app} from "../app.svelte.js";
import {commitField} from "../keys/commitField.js";
import type {BlockResult} from "../types.js";
import * as api from "./api.js";
import {composeBody} from "./body.js";
import {blockUnchanged, SaveConflict, saveRebasing, textUnchanged} from "./rebase.js";
import type {DisplaySpec, Pivots, Saved, Schema, SourceForm, Thumbnails} from "./types.js";

export type EditorTab = "source" | "display";

const PREVIEW_DELAY_MS = 350;
const INSPECT_DELAY_MS = 300;

function message(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

/** One block being edited (or a new one, `id` null, added after `after`). */
export class BlockDraft {
    readonly path: string;
    id = $state<string | null>(null);
    readonly after: string | null;
    revision: string;
    original: string;
    /** The block's place in the report when it opened (a conflict's Reload
     *  finds it there when its body, and so its id, changed). */
    ordinal: number | null = null;
    source = $state("");
    displays = $state<DisplaySpec[]>([]);
    /** The builder's fields; null while the source doesn't validate. */
    form = $state<SourceForm | null>(null);
    sourceError = $state<string | null>(null);
    warnings = $state<string[]>([]);
    argsFiles = $state<string[]>([]);
    tab = $state<EditorTab>("source");
    /** Which display the gallery and option form act on. */
    selected = $state(0);
    preview = $state<BlockResult | null>(null);
    previewError = $state<string | null>(null);
    thumbs = $state<Thumbnails | null>(null);
    saving = $state(false);
    saveError = $state<string | null>(null);
    /** The block changed on disk since the draft opened: Reload or Copy my text. */
    conflict = $state<string | null>(null);
    confirmDiscard = $state(false);
    #previewTimer: ReturnType<typeof setTimeout> | undefined;
    #inspectTimer: ReturnType<typeof setTimeout> | undefined;
    #thumbSource = "";
    #previewSeq = 0;
    /** The builder → source and source → builder replies arrive out of
     *  order; each carries the number it started with and is dropped when a
     *  later edit (on either side) has started since. */
    #buildSeq = 0;
    #inspectSeq = 0;
    /** The builder is ahead of `source`: its last change isn't written yet, or couldn't be. */
    #unbuilt = false;
    #building: Promise<void> = Promise.resolve();

    constructor(path: string, id: string | null, after: string | null, revision: string, body: string) {
        this.path = path;
        this.id = id;
        this.after = after;
        this.revision = revision;
        this.original = body;
    }

    get body(): string {
        return composeBody(this.source, this.displays);
    }

    /** The body as the fields first read it: a block written by hand
     *  (`donut` on its own line, options spread over lines) composes a little
     *  differently, and that alone isn't a change. */
    #loaded: string | null = null;

    get dirty(): boolean {
        if (this.id === null || this.#unbuilt) return true;
        return this.body.trim() !== (this.#loaded ?? this.original).trim();
    }

    /** Whether the draft says anything `body` doesn't. */
    changedFrom(body: string): boolean {
        return this.#unbuilt || this.body !== body;
    }

    /** `body` was written while the draft moved on: go on from it. A new block is now the one added. */
    written(saved: Saved, body: string): void {
        this.id = saved.id ?? this.id;
        this.revision = saved.revision ?? this.revision;
        this.original = body;
        this.#loaded = body;
    }

    /** Read `body` into the fields (the server parses it). */
    async load(body: string): Promise<void> {
        const seq = this.#startInspect();
        const read = await api.inspect(this.path, body);
        if (seq !== this.#inspectSeq) return;
        this.source = read.source;
        this.displays = read.displays.map((d) => ({type: d.type, options: d.options}));
        this.form = read.form;
        this.sourceError = read.error;
        this.warnings = read.warnings;
        this.argsFiles = read.form?.argsFiles ?? [];
        this.#loaded ??= this.body;
        this.schedulePreview(0);
    }

    /** The builder changed: the server writes the source and judges it. */
    applyForm(form: SourceForm): Promise<void> {
        this.form = form;
        this.#building = this.#build(form);
        return this.#building;
    }

    async #build(form: SourceForm): Promise<void> {
        const seq = this.#startBuild();
        this.#unbuilt = true;
        try {
            const built = await api.buildSource(form);
            if (seq !== this.#buildSeq) return;
            this.#unbuilt = false;
            this.source = built.source;
            this.sourceError = built.error;
            this.argsFiles = [];
            this.schedulePreview();
        } catch (error) {
            if (seq !== this.#buildSeq) return;
            this.sourceError = message(error);
        }
    }

    /** Wait until `source` says what the builder does, writing it again if
     *  that failed. False (with `sourceError`) when it still can't be written. */
    async settle(): Promise<boolean> {
        await this.#building;
        if (this.#unbuilt && this.form !== null) await this.applyForm(this.form);
        return !this.#unbuilt;
    }

    /** The raw source changed: re-read the builder's fields from it. */
    setSource(text: string): void {
        this.source = text;
        this.#unbuilt = false;
        // A build still in flight was for an older form; its source must not
        // overwrite what was just typed.
        this.#buildSeq++;
        clearTimeout(this.#inspectTimer);
        this.#inspectTimer = setTimeout(() => {
            const seq = this.#startInspect();
            void api
                .inspect(this.path, this.body)
                .then((read) => {
                    if (seq !== this.#inspectSeq) return;
                    if (read.form !== null) this.form = read.form;
                    this.sourceError = read.error;
                    this.warnings = read.warnings;
                    this.argsFiles = read.form?.argsFiles ?? [];
                })
                .catch((error: unknown) => {
                    if (seq === this.#inspectSeq) this.sourceError = message(error);
                });
        }, INSPECT_DELAY_MS);
        this.schedulePreview();
    }

    /** A builder edit: later than any source read pending or in flight, so
     *  those (and older builds) are dropped. Returns the build's number. */
    #startBuild(): number {
        clearTimeout(this.#inspectTimer);
        this.#inspectSeq++;
        return ++this.#buildSeq;
    }

    /** A source read: older builds and reads are dropped. */
    #startInspect(): number {
        this.#buildSeq++;
        return ++this.#inspectSeq;
    }

    setDisplays(displays: DisplaySpec[]): void {
        this.displays = displays;
        this.selected = Math.min(this.selected, Math.max(0, displays.length - 1));
        this.schedulePreview();
    }

    /** Set the selected display's type (a gallery pick); the first pick adds one. */
    pickType(type: string): void {
        if (type === "Table" && this.displays.length <= 1) {
            this.setDisplays([]);
            return;
        }
        const displays = [...this.displays];
        if (displays.length === 0) displays.push({type, options: []});
        else displays[this.selected] = {type, options: displays[this.selected]?.options ?? []};
        this.setDisplays(displays);
    }

    schedulePreview(delay = PREVIEW_DELAY_MS): void {
        clearTimeout(this.#previewTimer);
        this.#previewTimer = setTimeout(() => void this.refreshPreview(), delay);
    }

    async refreshPreview(): Promise<void> {
        const seq = ++this.#previewSeq;
        try {
            const result = await api.preview(this.path, this.id, this.body, 640);
            if (seq !== this.#previewSeq) return;
            this.preview = result;
            this.previewError = null;
        } catch (error) {
            if (seq !== this.#previewSeq) return;
            this.preview = null;
            this.previewError = message(error);
        }
        if (this.tab === "display") void this.refreshThumbs();
    }

    /** The type gallery's thumbnails, when the source changed since the last ones. */
    async refreshThumbs(): Promise<void> {
        if (this.#thumbSource === this.source && this.thumbs !== null) return;
        const source = this.source;
        this.#thumbSource = source;
        let thumbs: Thumbnails;
        try {
            thumbs = await api.thumbnails(this.path, this.id, composeBody(source, []));
        } catch (error) {
            thumbs = {error: message(error), kinds: []};
        }
        // Drawn from an older source: a later request's are on the way.
        if (source === this.#thumbSource) this.thumbs = thumbs;
    }

    showTab(tab: EditorTab): void {
        this.tab = tab;
        if (tab === "display") void this.refreshThumbs();
    }

    dispose(): void {
        clearTimeout(this.#previewTimer);
        clearTimeout(this.#inspectTimer);
        this.#buildSeq++;
        this.#inspectSeq++;
        this.#previewSeq++;
    }
}

/** A report's whole text in the source view (`E`). */
export interface SourceDraft {
    path: string;
    text: string;
    revision: string;
    original: string;
    error: string | null;
    /** The file changed on disk since the view opened: Reload or Copy my text. */
    conflict: string | null;
    saving: boolean;
    confirmDiscard: boolean;
}

/** Put the user's own text on the clipboard (a conflict's Copy my text). */
export async function copyText(text: string): Promise<void> {
    try {
        await navigator.clipboard.writeText(text);
        app.say("Copied your text.");
    } catch (error) {
        app.say(`Couldn't copy: ${message(error)}`, "error");
    }
}

export class EditorStore {
    draft = $state<BlockDraft | null>(null);
    sourceView = $state<SourceDraft | null>(null);
    addOpen = $state(false);
    newOpen = $state(false);
    /** The rename/move dialog and the journal chooser. */
    renameOpen = $state(false);
    journalsOpen = $state(false);
    /** The block a delete waits on confirmation for. */
    confirmDelete = $state<string | null>(null);
    schema = $state<Schema | null>(null);
    pivots = $state<Pivots | null>(null);
    loading = $state<string | null>(null);
    /** A create or duplicate is under way: a second click must not make another report. */
    #making = false;
    /** Args files writes stopped using that nothing else names: kept until
     *  the user deletes them (Delete) or keeps them (×). Never deleted by a save. */
    unusedArgs = $state<string[]>([]);

    get open(): boolean {
        return (
            this.draft !== null ||
            this.sourceView !== null ||
            this.addOpen ||
            this.newOpen ||
            this.renameOpen ||
            this.journalsOpen ||
            this.confirmDelete !== null
        );
    }

    async ensureSchema(): Promise<void> {
        if (this.schema !== null) return;
        try {
            this.schema = await api.fetchSchema();
        } catch (error) {
            app.say(`The editor's schema didn't load: ${message(error)}`, "error");
        }
    }

    /** `e`: edit block `id` of the report shown (or, when no block has that
     *  id any more, the block at `ordinal`). */
    async openBlock(id: string, ordinal: number | null = null): Promise<void> {
        const path = app.path;
        if (path === null) return;
        this.loading = "Opening the block…";
        try {
            await this.ensureSchema();
            const source = await api.fetchSource(path);
            const block = source.blocks.find((b) => b.id === id) ?? source.blocks.find((b) => ordinal !== null && b.ordinal === ordinal);
            if (block === undefined) throw new Error("that block is gone; the report changed");
            if (block.nested) throw new Error("this block is inside a list or a quote: edit it in the report's markdown (E)");
            const draft = new BlockDraft(path, block.id, null, source.revision, block.body);
            draft.ordinal = block.ordinal;
            await draft.load(block.body);
            this.draft = draft;
            void this.loadPivots(path);
        } catch (error) {
            app.say(`The block didn't open: ${message(error)}`, "error");
        } finally {
            this.loading = null;
        }
    }

    /** A new block, after `after` (or at the end), starting from `body`. */
    async openNewBlock(after: string | null, body = 'bal -M -b "6 months ago" --depth=1\n\nBar\n'): Promise<void> {
        const path = app.path;
        if (path === null) return;
        this.addOpen = false;
        try {
            await this.ensureSchema();
            const source = await api.fetchSource(path);
            const draft = new BlockDraft(path, null, after, source.revision, "");
            await draft.load(body);
            this.draft = draft;
            void this.loadPivots(path);
        } catch (error) {
            app.say(`The new block didn't open: ${message(error)}`, "error");
        }
    }

    async loadPivots(path: string): Promise<void> {
        try {
            this.pivots = await api.fetchPivots(path);
        } catch {
            this.pivots = null;
        }
    }

    /** `mod+s` in the drawer. A 409 re-reads the report: when the block is
     *  still as the draft found it, the save goes again over the new
     *  revision; else the drawer shows the conflict. */
    async saveDraft(): Promise<void> {
        const draft = this.draft;
        if (draft === null || draft.saving) return;
        draft.saving = true;
        draft.saveError = null;
        draft.conflict = null;
        try {
            if (!(await draft.settle())) {
                draft.saveError = `The builder's last change couldn't be written into the block: ${draft.sourceError ?? "no answer"}`;
                return;
            }
            // Discarded while the build was waited for.
            if (this.draft !== draft) return;
            const body = draft.body;
            const {saved, revision} = await saveRebasing(
                draft.revision,
                (revision) => (draft.id === null ? api.addBlock(draft.path, draft.after, body, revision) : api.saveBlock(draft.path, draft.id, body, revision)),
                () => api.fetchSource(draft.path),
                (current) => blockUnchanged(draft, current)
            );
            draft.revision = revision;
            const done = draft.id === null ? "Added the block" : "Saved the block";
            // Typed during the save: the drawer stays, over what was written.
            if (this.draft === draft) commitField();
            if (this.draft === draft && draft.changedFrom(body)) {
                draft.written(saved, body);
                this.afterWrite({...saved, id: null}, `${done}, without what you changed since.`);
                return;
            }
            draft.dispose();
            if (this.draft === draft) this.draft = null;
            this.afterWrite(saved, `${done}.`);
        } catch (error) {
            if (error instanceof SaveConflict) draft.conflict = error.message;
            else draft.saveError = message(error);
        } finally {
            draft.saving = false;
        }
    }

    /** The conflict's Reload: the drawer again over the file as it is now (the draft's edits go). */
    async reloadDraft(): Promise<void> {
        const draft = this.draft;
        if (draft === null) return;
        draft.dispose();
        this.draft = null;
        if (draft.id === null) await this.openNewBlock(draft.after);
        else await this.openBlock(draft.id, draft.ordinal);
    }

    /** The conflict's Copy my text: the draft's block text. */
    async copyDraft(): Promise<void> {
        if (this.draft !== null) await copyText(this.draft.body);
    }

    /** Esc in the drawer: close, asking first when there are changes. */
    requestCloseDraft(): void {
        const draft = this.draft;
        if (draft === null) return;
        if (draft.dirty && !draft.confirmDiscard) {
            draft.confirmDiscard = true;
            return;
        }
        draft.dispose();
        this.draft = null;
    }

    /** Tell the user what a write did, and refocus its block once the page reloads. */
    afterWrite(saved: Saved, done: string): void {
        const notes = [done];
        if (saved.snapshot !== null) notes.push(saved.snapshot);
        this.unusedArgs = [...this.unusedArgs, ...saved.unused.filter((p) => !this.unusedArgs.includes(p))];
        app.say(notes.join(" "), saved.snapshot !== null ? "error" : "info");
        if (saved.id !== null) app.focusAfterReload(saved.id);
        void app.loadDetail();
    }

    /** The unused-args notice's Delete: the server deletes the file only if
     *  it is still an args file in the folder that nothing names. */
    async deleteUnusedArgs(path: string): Promise<void> {
        try {
            const done = await api.deleteArgs(path);
            app.say(`Deleted ${done.removed}.`);
        } catch (error) {
            app.say(`${path} wasn't deleted: ${message(error)}`, "error");
        }
        this.keepUnusedArgs(path);
    }

    /** The notice's ×: keep the file and stop asking. */
    keepUnusedArgs(path: string): void {
        this.unusedArgs = this.unusedArgs.filter((p) => p !== path);
    }

    /** The current revision and run `write` with it (moves, deletes, adds from a list). */
    async #write(what: string, write: (path: string, revision: string) => Promise<Saved>, done: string): Promise<void> {
        const path = app.path;
        if (path === null) return;
        try {
            const source = await api.fetchSource(path);
            this.afterWrite(await write(path, source.revision), done);
        } catch (error) {
            app.say(`${what}: ${message(error)}`, "error");
        }
    }

    move(direction: "up" | "down"): void {
        const id = app.focusedBlock;
        if (id === null) return;
        void this.#write("The block didn't move", (path, revision) => api.moveBlock(path, id, direction, revision), `Moved the block ${direction}.`);
    }

    askDelete(): void {
        if (app.focusedBlock !== null) this.confirmDelete = app.focusedBlock;
    }

    async confirmDeleteBlock(): Promise<void> {
        const id = this.confirmDelete;
        this.confirmDelete = null;
        if (id === null) return;
        app.focusedBlock = null;
        await this.#write("The block wasn't deleted", (path, revision) => api.deleteBlock(path, id, revision), "Deleted the block.");
    }

    /** A tracker's one-click block, added at once at the end of the report (where it doesn't move the others). */
    async addBody(body: string): Promise<void> {
        this.addOpen = false;
        await this.#write("The block wasn't added", (path, revision) => api.addBlock(path, null, body, revision), "Added the block.");
    }

    // ---- the source view ----

    async openSource(): Promise<void> {
        const path = app.path;
        if (path === null) return;
        try {
            const source = await api.fetchSource(path);
            this.sourceView = {
                path,
                text: source.text,
                revision: source.revision,
                original: source.text,
                error: null,
                conflict: null,
                saving: false,
                confirmDiscard: false,
            };
        } catch (error) {
            app.say(`The source didn't open: ${message(error)}`, "error");
        }
    }

    /** `mod+s` in the source view. The server takes a file changed only in
     *  snapshot regions; any other change is a conflict unless the file is
     *  back to what the view opened. */
    async saveSourceView(): Promise<void> {
        const view = this.sourceView;
        if (view === null || view.saving) return;
        view.saving = true;
        view.error = null;
        view.conflict = null;
        try {
            const text = view.text;
            const {saved} = await saveRebasing(
                view.revision,
                (revision) => api.saveSource(view.path, text, revision),
                () => api.fetchSource(view.path),
                (current) => textUnchanged(view.original, current)
            );
            const open = this.sourceView === view;
            const typed = open && view.text !== text;
            if (open && !typed) this.sourceView = null;
            if (typed) {
                // Typed during the save: the view stays, over what was written.
                view.original = text;
                view.revision = saved.revision ?? view.revision;
            }
            this.afterWrite({...saved, id: null}, typed ? "Saved the report, without what you typed since." : "Saved the report.");
        } catch (error) {
            if (error instanceof SaveConflict) view.conflict = error.message;
            else view.error = message(error);
        } finally {
            view.saving = false;
        }
    }

    /** The conflict's Reload: the source view over the file as it is now. */
    async reloadSource(): Promise<void> {
        this.sourceView = null;
        await this.openSource();
    }

    async copySource(): Promise<void> {
        if (this.sourceView !== null) await copyText(this.sourceView.text);
    }

    requestCloseSource(): void {
        const view = this.sourceView;
        if (view === null) return;
        if (view.text !== view.original && !view.confirmDiscard) {
            view.confirmDiscard = true;
            return;
        }
        this.sourceView = null;
    }

    // ---- reports ----

    /** Create a report and open it; `edit` opens its first block's editor, `onMade` gets its path just before it opens. */
    async create(body: Parameters<typeof api.createReport>[0], edit: boolean, onMade?: (path: string) => void): Promise<void> {
        if (this.#making) return;
        this.#making = true;
        try {
            const made = await api.createReport(body);
            this.newOpen = false;
            await app.loadFolder();
            // Tagged with the new report's path: only its load opens the editor.
            if (edit) app.editAfterLoad = made.path;
            onMade?.(made.path);
            app.open(made.path);
            app.say(`Created ${made.path}.`);
        } catch (error) {
            app.say(`The report wasn't created: ${message(error)}`, "error");
        } finally {
            this.#making = false;
        }
    }

    /** Rename or move the report shown to `to` (root-relative), then show it there. */
    async rename(to: string): Promise<boolean> {
        const path = app.path;
        if (path === null) return false;
        try {
            const source = await api.fetchSource(path);
            const moved = await api.renameReport(path, to, source.revision);
            this.renameOpen = false;
            await app.loadFolder();
            app.open(moved.path);
            const notes = [`Moved to ${moved.path}.`];
            const rewritten = moved.rewritten?.length ?? 0;
            if (rewritten > 0) notes.push(`${rewritten === 1 ? "One path" : `${rewritten} paths`} rewritten to still point at the same files.`);
            if (moved.note !== null) notes.push(moved.note);
            app.say(notes.join(" "), moved.note === null ? "info" : "error");
            return true;
        } catch (error) {
            app.say(`The report wasn't moved: ${message(error)}`, "error");
            return false;
        }
    }

    /** Set the journals the report shown reads (root-relative; written relative to it). */
    async setJournals(journals: string[]): Promise<boolean> {
        const path = app.path;
        if (path === null) return false;
        try {
            const source = await api.fetchSource(path);
            const saved = await api.setJournals(path, journals, source.revision);
            this.journalsOpen = false;
            this.afterWrite(
                {...saved, id: null},
                journals.length === 0 ? "The report uses the folder's own journal choice." : `The report reads ${journals.join(", ")}.`
            );
            return true;
        } catch (error) {
            app.say(`The journals weren't changed: ${message(error)}`, "error");
            return false;
        }
    }

    /** Rewrite the report's `/x` journal entries relative to it (the problems drawer's fix). */
    async makeRelative(): Promise<void> {
        await this.#write("The journal wasn't changed", (path, revision) => api.makeRelative(path, revision), "The journal is now relative to the report.");
    }

    async duplicate(): Promise<void> {
        const path = app.path;
        if (path === null || this.#making) return;
        this.#making = true;
        try {
            const made = await api.duplicateReport(path);
            await app.loadFolder();
            app.open(made.path);
            app.say(`Duplicated as ${made.path}.`);
        } catch (error) {
            app.say(`The report wasn't duplicated: ${message(error)}`, "error");
        } finally {
            this.#making = false;
        }
    }

    async refreshSnapshots(): Promise<void> {
        const path = app.path;
        if (path === null) return;
        app.busy = "Refreshing snapshots…";
        try {
            const done = await api.refreshSnapshots(path);
            app.say(done.changed ? "Snapshots refreshed." : "The snapshots were already current.");
        } catch (error) {
            app.say(`The snapshots weren't refreshed: ${message(error)}`, "error");
        } finally {
            app.busy = null;
        }
    }
}

export const editor = new EditorStore();

// Lock Books asks about them.
holdUnsaved({
    what: "the block you're editing",
    dirty: () => editor.draft?.dirty === true,
    save: () => editor.saveDraft().then(() => editor.draft === null),
});
holdUnsaved({
    what: "the report's text",
    dirty: () => editor.sourceView !== null && editor.sourceView.text !== editor.sourceView.original,
    save: () => editor.saveSourceView().then(() => editor.sourceView === null),
});
