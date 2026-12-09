// Saves after the file changed on disk (decisions 2026-12-09, item 2).
//
// The server already takes a save whose file changed only in snapshot
// regions. Any other change answers 409; then the editor re-reads the file
// and, when the part it edits is still what the draft started from (the
// block, or the whole text for the source view, or the layout), saves again
// over the new revision. Otherwise it is a real conflict: the editor shows
// Reload (lose my edits) and Copy my text.
import {ConflictError} from "#ui/api/client.js";
import type {ReportSource} from "./types.js";

/** What a block draft started from: its block (null for a new one) and where a new one goes. */
export interface BlockStart {
    id: string | null;
    after: string | null;
    original: string;
}

/** Whether the block the draft edits is still on disk as the draft found it (a new block: its anchor is still there). */
export function blockUnchanged(start: BlockStart, current: ReportSource): boolean {
    if (start.id === null) return start.after === null || current.blocks.some((b) => b.id === start.after);
    const block = current.blocks.find((b) => b.id === start.id);
    return block !== undefined && !block.nested && block.body === start.original;
}

/** The source view edits the whole text: only an unchanged file rebases. */
export const textUnchanged = (original: string, current: ReportSource): boolean => current.text === original;

/** A real conflict: the part being edited changed on disk. */
export class SaveConflict extends Error {
    constructor(message: string) {
        super(message);
        this.name = "SaveConflict";
    }
}

/**
 * `save(revision)`; on a 409, `reread()` the file and, when `unchanged(current)`,
 * save once more over its revision. Resolves with the save's answer and the
 * revision it was made over; rejects with a {@link SaveConflict} when the part
 * being edited changed (or the retry met another change), else with the
 * save's own error.
 */
export async function saveRebasing<T, C extends {revision: string}>(
    revision: string,
    save: (revision: string) => Promise<T>,
    reread: () => Promise<C>,
    unchanged: (current: C) => boolean
): Promise<{saved: T; revision: string}> {
    try {
        return {saved: await save(revision), revision};
    } catch (error) {
        if (!(error instanceof ConflictError)) throw error;
        const current = await reread();
        if (!unchanged(current)) throw new SaveConflict("This report changed on disk where you were editing.");
        try {
            return {saved: await save(current.revision), revision: current.revision};
        } catch (again) {
            if (again instanceof ConflictError) throw new SaveConflict("This report is still changing on disk.");
            throw again;
        }
    }
}
