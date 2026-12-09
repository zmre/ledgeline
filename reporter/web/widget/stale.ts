// A page that no longer shows the report on disk (plan 58 D1). The widget
// mounts one container per fence when the page loads; the server renders the
// report as it is now. A block added, removed or a source edit that changed
// the count means the page is out of date: it reloads, once for each text
// (if MBR hasn't caught up yet, a second reload would only loop). The "already
// reloaded" marker must outlive the reload: sessionStorage, else window.name
// (decisions 2026-12-09), else this page's memory.

import type {RenderAll} from "../src/lib/types";

/** Where the widget remembers the text it last reloaded for (sessionStorage, else window.name, else this page's memory). */
export interface ReloadMemory {
    getItem(key: string): string | null;
    setItem(key: string, value: string): void;
    removeItem(key: string): void;
}

/** Whether `body` has blocks the page's `fences` don't (or fewer). */
export function isStale(fences: number, body: RenderAll): boolean {
    return body.blocks.length !== fences || body.blocks.some((b) => b.ordinal >= fences);
}

/**
 * Whether to reload for `body`: stale, and not already reloaded for this
 * same text. A page that matches forgets the last reload.
 */
export function shouldReload(memory: ReloadMemory | null, path: string, fences: number, body: RenderAll): boolean {
    const key = `lr-reloaded:${path}`;
    const remember = memory ?? pageMemory;
    if (!isStale(fences, body)) {
        remember.removeItem(key);
        return false;
    }
    const signature = body.blocks.map((b) => b.id).join(",");
    if (remember.getItem(key) === signature) return false;
    remember.setItem(key, signature);
    return true;
}

/**
 * The fallback when sessionStorage can't be used (storage blocked, a
 * sandboxed frame): this page's own memory, so a mismatch reloads at most
 * once per page instead of on every render. It doesn't outlive a reload.
 */
export function inMemory(): ReloadMemory {
    const items = new Map<string, string>();
    return {
        getItem: (key) => items.get(key) ?? null,
        setItem: (key, value) => void items.set(key, value),
        removeItem: (key) => void items.delete(key),
    };
}

const pageMemory = inMemory();

/** Marks the widget's part of `window.name`. */
export const WINDOW_NAME_PREFIX = "lr-stale:";

/** `name` split into what was there before the widget and the widget's items. */
function splitName(name: string): {original: string; items: Record<string, string>} {
    const at = name.lastIndexOf(WINDOW_NAME_PREFIX);
    if (at < 0 || (at > 0 && name[at - 1] !== "\n")) return {original: name, items: {}};
    try {
        const parsed: unknown = JSON.parse(name.slice(at + WINDOW_NAME_PREFIX.length));
        if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return {original: name, items: {}};
        const items: Record<string, string> = {};
        for (const [key, value] of Object.entries(parsed)) if (typeof value === "string") items[key] = value;
        return {original: at === 0 ? "" : name.slice(0, at - 1), items};
    } catch {
        return {original: name, items: {}};
    }
}

/**
 * The fallback when sessionStorage can't be used: `window.name`, which a
 * reload keeps (it belongs to the frame, not the document). The widget's
 * items go after whatever the name already held, as JSON behind
 * {@link WINDOW_NAME_PREFIX} on a line of their own; an empty memory gives
 * the name back exactly as it was. Nothing else in the page uses the name
 * (MBR's scripts don't; Reporter's frame has no `name`).
 */
export function windowNameMemory(win: {name: string}): ReloadMemory {
    const write = (original: string, items: Record<string, string>): void => {
        const json = JSON.stringify(items);
        win.name = json === "{}" ? original : `${original}${original === "" ? "" : "\n"}${WINDOW_NAME_PREFIX}${json}`;
    };
    return {
        getItem: (key) => splitName(win.name).items[key] ?? null,
        setItem: (key, value) => {
            const {original, items} = splitName(win.name);
            items[key] = value;
            write(original, items);
        },
        removeItem: (key) => {
            const {original, items} = splitName(win.name);
            if (!(key in items)) return;
            delete items[key];
            write(original, items);
        },
    };
}
