// Finding trackers: the Metrics filter field, its sort order,
// and `⌘P`'s tracker and report rows. Pure: no DOM, no state.

import {slotLabel} from "./quicklog.js";
import type {Tracker} from "./types.js";

export const SORTS = ["recent", "name", "kind"] as const;
export type TrackerSort = (typeof SORTS)[number];

export const SORT_LABELS: Record<TrackerSort, string> = {name: "Name", recent: "Recently logged", kind: "Kind"};

/** The next sort order after `sort` (the `s` key cycles). */
export function nextSort(sort: TrackerSort): TrackerSort {
    return SORTS[(SORTS.indexOf(sort) + 1) % SORTS.length];
}

/** The words of `query`, lower case. */
function words(query: string): string[] {
    return query
        .toLowerCase()
        .split(/\s+/)
        .filter((w) => w !== "");
}

/** What a tracker is found by: its account, kind and unit. */
const haystack = (t: Tracker): string => `${t.account} ${t.kind} ${t.unit ?? ""}`.toLowerCase();

/** Trackers matching every word of `query` (in the account, kind or unit), in their order. */
export function filterTrackers(trackers: readonly Tracker[], query: string): Tracker[] {
    const wanted = words(query);
    if (wanted.length === 0) return [...trackers];
    return trackers.filter((t) => {
        const text = haystack(t);
        return wanted.every((w) => text.includes(w));
    });
}

/** The day `t` was last logged; "" when never. */
export const lastLogged = (t: Tracker): string => t.card?.last ?? "";

/** `trackers` in `sort` order (stable; ties by account); `last` gives the day each was logged. */
export function sortTrackers(trackers: readonly Tracker[], sort: TrackerSort, last: (t: Tracker) => string = lastLogged): Tracker[] {
    const byName = (a: Tracker, b: Tracker): number => a.account.localeCompare(b.account);
    const compare: Record<TrackerSort, (a: Tracker, b: Tracker) => number> = {
        name: byName,
        recent: (a, b) => last(b).localeCompare(last(a)) || byName(a, b),
        kind: (a, b) => a.kind.localeCompare(b.kind) || byName(a, b),
    };
    return [...trackers].sort(compare[sort]);
}

/** A `⌘P` row that opens a report or a tracker. */
export type FindRow =
    | {kind: "report"; key: string; label: string; detail: string; path: string}
    | {kind: "tracker"; key: string; label: string; detail: string; journal: string; account: string};

/**
 * `⌘P`'s report and tracker rows for `query` (none with no query): every
 * word in the title or path, or the tracker's account, kind or unit.
 * Reports first, then trackers, each in their own order, `max` in all.
 */
export function findRows(query: string, reports: readonly {path: string; title: string}[], trackers: readonly Tracker[], max = 8): FindRow[] {
    const wanted = words(query);
    if (wanted.length === 0) return [];
    const hits = (text: string): boolean => wanted.every((w) => text.includes(w));
    const reportRows: FindRow[] = reports
        .filter((r) => hits(`${r.title} ${r.path}`.toLowerCase()))
        .map((r) => ({kind: "report", key: `report:${r.path}`, label: r.title || r.path, detail: r.path, path: r.path}));
    const trackerRows: FindRow[] = filterTrackers(trackers, query).map((t) => ({
        kind: "tracker",
        key: `tracker:${t.journal}|${t.account}`,
        label: slotLabel({account: t.account, from: null, place: t.place}),
        detail: t.unit === null ? t.kind : `${t.kind} · ${t.unit}`,
        journal: t.journal,
        account: t.account,
    }));
    return [...reportRows, ...trackerRows].slice(0, max);
}
