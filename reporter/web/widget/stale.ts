// A page that no longer shows the report on disk (plan 58 D1). The widget
// mounts one container per fence when the page loads; the server renders the
// report as it is now. A block added, removed or a source edit that changed
// the count means the page is out of date: it reloads, once for each text
// (if MBR hasn't caught up yet, a second reload would only loop).

import type {RenderAll} from "../src/lib/types";

/** Where the widget remembers the text it last reloaded for (sessionStorage, else this page's memory). */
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
