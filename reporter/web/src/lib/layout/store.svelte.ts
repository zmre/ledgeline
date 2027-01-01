// The layout editor's state: one draft while the editor is
// open (the canvas, the sections' areas, or the raw text), the compact
// template the server writes for it, and Save (Revision-checked; the
// watcher's `changed` then reloads the report as for any edit).
import {holdUnsaved} from "#ui/lockedBooks/unsaved.js";
import {app} from "../app.svelte.js";
import {copyText} from "../editor/editor.svelte.js";
import {SaveConflict, saveRebasing} from "../editor/rebase.js";
import type {Saved} from "../editor/types.js";
import {commitField} from "../keys/commitField.js";
import * as api from "./api.js";
import {
    addArea,
    assign,
    defaultLayout,
    initialAssignment,
    nameForNewArea,
    pruneAssignment,
    removeArea,
    renameArea,
    reshapeArea,
    sameLayout,
    sectionIn,
    type Area,
    type Assignment,
    type Layout,
    type Rect,
    type SectionInfo,
} from "./model.js";

const COMPACT_DELAY_MS = 150;

function message(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}

export type LayoutMode = "canvas" | "raw";

/** Whether the layout on disk is still what the editor opened: the
 *  template, the gap and the sections. */
export function layoutUnchanged(started: api.LayoutSource, current: api.LayoutSource): boolean {
    return current.template === started.template && current.gap === started.gap && JSON.stringify(current.sections) === JSON.stringify(started.sections);
}

export class LayoutDraft {
    readonly path: string;
    revision: string;
    /** What the editor opened, for a save after the file changed on disk. */
    started: api.LayoutSource;
    readonly sections: SectionInfo[];
    /** Why the file's template can't be drawn (the raw field shows then). */
    readonly undrawable: string | null;
    readonly hadTemplate: boolean;
    layout = $state<Layout>(defaultLayout());
    assignment = $state<Assignment>([]);
    mode = $state<LayoutMode>("canvas");
    rawTemplate = $state("");
    rawGap = $state("");
    /** The compact template the server writes for the canvas, and why not. */
    compact = $state<string | null>(null);
    compactError = $state<string | null>(null);
    /** The last thing the editor did or refused, read out by a live region. */
    status = $state("");
    saving = $state(false);
    saveError = $state<string | null>(null);
    /** The layout changed on disk since the editor opened: Reload or Copy my text. */
    conflict = $state<string | null>(null);
    confirmDiscard = $state(false);
    /** Leaving changed text for the canvas waits for the author's yes. */
    confirmCanvas = $state(false);
    /** "Edit as text" is waiting on the server's compaction. */
    switching = $state(false);
    #original: {layout: Layout; assignment: Assignment; raw: string; gap: string};
    #compactTimer: ReturnType<typeof setTimeout> | undefined;
    #compactSeq = 0;
    /** The text as the raw fields first showed it. */
    #shownText: {template: string; gap: string};

    constructor(source: api.LayoutSource) {
        this.path = source.path;
        this.revision = source.revision;
        this.started = source;
        this.sections = source.sections;
        this.undrawable = source.undrawable;
        this.hadTemplate = source.template !== null;
        const layout = source.layout ?? defaultLayout();
        this.layout = layout;
        this.assignment = source.layout === null ? source.sections.map(() => null) : initialAssignment(layout, source.sections);
        this.mode = source.undrawable === null ? "canvas" : "raw";
        this.rawTemplate = source.template ?? "";
        this.rawGap = source.gap ?? "";
        this.compact = source.compact;
        this.#shownText = {template: this.rawTemplate, gap: this.rawGap};
        this.#original = {layout, assignment: [...this.assignment], raw: this.rawTemplate, gap: this.rawGap};
    }

    /** The draft as frontmatter text (a conflict's Copy my text). */
    get text(): string {
        const template = this.mode === "raw" ? this.rawTemplate : (this.compact ?? "");
        const gap = this.mode === "raw" ? this.rawGap.trim() : (this.layout.gap ?? "");
        return `grid-template: '${template}'${gap === "" ? "" : `\ngrid-gap: ${gap}`}\n`;
    }

    get dirty(): boolean {
        if (this.mode === "raw") return this.rawTemplate.trim() !== this.#original.raw.trim() || this.rawGap.trim() !== this.#original.gap.trim();
        return !sameLayout(this.layout, this.#original.layout) || this.assignment.some((a, i) => a !== this.#original.assignment[i]);
    }

    /** Everything the author can change, as one string: whether a save still says it all. */
    get state(): string {
        return JSON.stringify([this.layout, this.assignment, this.rawTemplate, this.rawGap]);
    }

    /** `raw` or the canvas was written while the draft moved on: go on from it. */
    async written(saved: Saved, content: {raw: {template: string; gap: string}} | {layout: Layout; assignment: Assignment}): Promise<void> {
        this.revision = saved.revision ?? this.revision;
        if ("raw" in content) {
            this.#original = {...this.#original, raw: content.raw.template, gap: content.raw.gap};
            this.#shownText = content.raw;
        } else this.#original = {...this.#original, layout: content.layout, assignment: content.assignment};
        // The template as the server wrote it, for a save after the file
        // changes again. Without it such a save is a conflict, never a loss.
        const now = await api.fetchLayout(this.path).catch(() => null);
        if (now?.revision === this.revision) this.started = now;
    }

    /** Ask the server for the compact template (debounced; the latest answer wins). */
    scheduleCompact(): void {
        clearTimeout(this.#compactTimer);
        const layout = $state.snapshot(this.layout);
        this.#compactTimer = setTimeout(() => {
            const seq = ++this.#compactSeq;
            api.compactTemplate(layout)
                .then((answer) => {
                    if (seq !== this.#compactSeq) return;
                    this.compact = answer.template;
                    this.compactError = null;
                })
                .catch((error: unknown) => {
                    if (seq !== this.#compactSeq) return;
                    this.compact = null;
                    this.compactError = message(error);
                });
        }, COMPACT_DELAY_MS);
    }

    /** Draw `rect` as a new area: the first section without one takes it, and names it. */
    draw(rect: Rect): Area | null {
        const {name, section} = nameForNewArea(this.layout, this.assignment, this.sections);
        const next = addArea(this.layout, rect, name);
        if ("error" in next) {
            this.status = next.error;
            return null;
        }
        this.layout = next;
        if (section !== null) this.assignment = assign(this.assignment, section, name);
        const title = section === null ? null : this.sections[section]?.title;
        this.status = title == null ? `Added area “${name}”.` : `Added area “${name}” for “${title}”.`;
        return next.areas.find((a) => a.name === name) ?? null;
    }

    /** Move or resize area `name` to `rect`; false (with the reason in `status`) when it won't fit there. */
    reshape(name: string, rect: Rect): boolean {
        const next = reshapeArea(this.layout, name, rect);
        if ("error" in next) {
            this.status = next.error;
            return false;
        }
        this.layout = next;
        this.status = `Area “${name}”: row ${rect.row + 1}, column ${rect.column + 1}, ${rect.rows} by ${rect.columns}.`;
        return true;
    }

    remove(area: string): void {
        this.layout = removeArea(this.layout, area);
        this.assignment = pruneAssignment(this.layout, this.assignment);
        this.status = `Removed area “${area}”.`;
    }

    /** Rename an area; the reason when the name won't do. */
    rename(from: string, to: string): string | null {
        const next = renameArea(this.layout, this.assignment, from, to);
        if ("error" in next) return next.error;
        this.layout = next.layout;
        this.assignment = next.assignment;
        if (from !== to.trim()) this.status = `Renamed “${from}” to “${to.trim()}”.`;
        return null;
    }

    /** Put section `index` in `area` (null: after the areas). */
    place(index: number, area: string | null): void {
        this.assignment = assign(this.assignment, index, area);
        const title = this.sections[index]?.title ?? `Section ${index + 1}`;
        this.status = area === null ? `“${title}” goes after the areas.` : `“${title}” goes in “${area}”.`;
    }

    setLayout(layout: Layout, removed: string[] = []): void {
        this.layout = layout;
        this.assignment = pruneAssignment(layout, this.assignment);
        if (removed.length > 0) this.status = `Removed ${removed.map((r) => `“${r}”`).join(", ")}: outside the grid.`;
    }

    sectionIn(area: string): SectionInfo | null {
        const at = sectionIn(this.assignment, area);
        return at === null ? null : (this.sections[at] ?? null);
    }

    /**
     * Leave the raw text for the canvas as it was, or a fresh one when the
     * file's template can't be drawn. Text changes don't carry over, so
     * with any the first call only asks. The file keeps its template until Save.
     */
    requestCanvas(): void {
        const changed = this.rawTemplate !== this.#shownText.template || this.rawGap !== this.#shownText.gap;
        if (changed && !this.confirmCanvas) {
            this.confirmCanvas = true;
            return;
        }
        this.confirmCanvas = false;
        this.mode = "canvas";
        this.status = this.undrawable === null ? "The canvas, as it was before the text." : "A new 12 × 12 canvas: draw the areas.";
    }

    /**
     * Edit the canvas's template as text: the compact template of the canvas
     * as it is now, asked for there and then (the debounced one may be stale
     * or still pending). When that fails, an unchanged canvas falls back to
     * the file's own template; a changed one stays, with the error, rather
     * than drop the changes.
     */
    async editAsText(): Promise<void> {
        if (this.mode !== "canvas" || this.switching) return;
        clearTimeout(this.#compactTimer);
        const seq = ++this.#compactSeq;
        const layout = $state.snapshot(this.layout);
        this.switching = true;
        try {
            let template: string | null;
            try {
                template = (await api.compactTemplate(layout)).template;
                this.compact = template;
                this.compactError = null;
            } catch (error) {
                if (this.dirty) {
                    this.compactError = message(error);
                    this.status = `The canvas can't be shown as text: ${this.compactError}`;
                    return;
                }
                template = null;
            }
            // The canvas changed while the server answered: its text is stale.
            if (seq !== this.#compactSeq || !sameLayout(layout, this.layout)) {
                this.status = "The canvas changed: choose Edit as text again.";
                return;
            }
            this.rawTemplate = template ?? this.rawTemplate;
            this.rawGap = this.layout.gap ?? "";
            this.#shownText = {template: this.rawTemplate, gap: this.rawGap};
            this.mode = "raw";
        } finally {
            this.switching = false;
        }
    }

    dispose(): void {
        clearTimeout(this.#compactTimer);
        this.#compactSeq++;
    }
}

export class LayoutStore {
    draft = $state<LayoutDraft | null>(null);
    loading = $state(false);
    #afterCreate: string | null = null;

    get open(): boolean {
        return this.draft !== null || this.loading;
    }

    /** "Layout…": open the editor on the report shown. */
    async openEditor(): Promise<void> {
        const path = app.path;
        if (path === null || this.open) return;
        this.loading = true;
        try {
            const source = await api.fetchLayout(path);
            // Another report is shown now: its layout isn't this one.
            if (app.path === path) this.draft = new LayoutDraft(source);
        } catch (error) {
            app.say(`The layout didn't open: ${message(error)}`, "error");
        } finally {
            this.loading = false;
        }
    }

    /** The dashboard just created at `path` opens in the editor once it has loaded. */
    openAfterCreate(path: string): void {
        this.#afterCreate = path;
    }

    /** A report finished loading: open the editor if it is the dashboard just created. */
    onLoaded(path: string): void {
        if (path !== this.#afterCreate) return;
        this.#afterCreate = null;
        void this.openEditor();
    }

    /** Save. A 409 re-reads the layout: unchanged on disk, the save goes
     *  again over the new revision; else the editor shows the conflict. */
    async save(): Promise<void> {
        const draft = this.draft;
        if (draft === null || draft.saving) return;
        draft.saving = true;
        draft.saveError = null;
        draft.conflict = null;
        try {
            const raw = draft.mode === "raw";
            const gap = draft.rawGap.trim();
            const template = draft.rawTemplate;
            const layout = $state.snapshot(draft.layout);
            const assignment = $state.snapshot(draft.assignment);
            const sent = draft.state;
            const {saved, revision} = await saveRebasing(
                draft.revision,
                (revision) =>
                    raw ? api.saveRawLayout(draft.path, revision, template, gap === "" ? null : gap) : api.saveLayout(draft.path, revision, layout, assignment),
                () => api.fetchLayout(draft.path),
                (current) => layoutUnchanged(draft.started, current)
            );
            draft.revision = revision;
            // Changed during the save: the editor stays, over what was written.
            if (this.draft === draft) commitField();
            if (this.draft === draft && draft.state !== sent) {
                await draft.written(saved, raw ? {raw: {template, gap}} : {layout, assignment});
                app.say("Saved the layout, without what you changed since.");
                await app.loadDetail();
                return;
            }
            draft.dispose();
            if (this.draft === draft) this.draft = null;
            app.say("Saved the layout.");
            await app.loadDetail();
            if (app.path === draft.path && app.view !== "dashboard") await app.showView("dashboard");
        } catch (error) {
            if (error instanceof SaveConflict) draft.conflict = error.message;
            else draft.saveError = message(error);
        } finally {
            draft.saving = false;
        }
    }

    /** The conflict's Reload: the editor again over the file as it is now. */
    async reload(): Promise<void> {
        const draft = this.draft;
        if (draft === null) return;
        draft.dispose();
        this.draft = null;
        await this.openEditor();
    }

    /** The conflict's Copy my text: the draft's `grid-template` (and gap) lines. */
    async copyDraft(): Promise<void> {
        if (this.draft !== null) await copyText(this.draft.text);
    }

    /** Escape: close, asking first when there are changes. */
    requestClose(): void {
        const draft = this.draft;
        if (draft === null) return;
        if (draft.dirty && !draft.confirmDiscard) {
            draft.confirmDiscard = true;
            return;
        }
        draft.dispose();
        this.draft = null;
    }
}

export const layoutEditor = new LayoutStore();

// Lock Books asks about it.
holdUnsaved({
    what: "the dashboard's layout",
    dirty: () => layoutEditor.draft?.dirty === true,
    save: () => layoutEditor.save().then(() => layoutEditor.draft === null),
});
