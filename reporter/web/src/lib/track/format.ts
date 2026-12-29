// Pure helpers for Track's cards: how full a ring is, what a value reads as,
// the streak in words. No DOM, no state.

import type {Card, Chip, DayDot, Entry, EntryAccount, Tracker} from "./types.js";

/** How far toward the goal, 0–1 (a ring never draws past full); null without a goal. */
export function ringFraction(card: Card | null, better: Tracker["better"] = null): number | null {
    if (card === null || card.goal === null) return null;
    // A negative goal (income, a liability) is reached below zero: read both the other way up.
    const flip = Number(card.goal) < 0 ? -1 : 1;
    const goal = flip * Number(card.goal);
    const value = flip * Number(card.value ?? "0");
    if (!Number.isFinite(goal) || !Number.isFinite(value) || goal <= 0) return null;
    // A down-goal, or a level not told to go up: how close the reading is to the target from above.
    if (better === "down" || (card.span === null && better !== "up")) {
        if (card.value === null) return 0;
        return value <= goal ? 1 : Math.max(0, Math.min(1, goal / value));
    }
    return Math.max(0, Math.min(1, value / goal));
}

/** `3.1 mi`, `4`, or `–` for nothing logged. */
export function withUnit(value: string | null, unit: string | null): string {
    if (value === null) return "–";
    return unit === null || unit === "" ? value : `${value} ${unit}`;
}

/** The card's main line: `7.5 / 20 mi this week`, `180.2 lb`, `done today`. */
export function cardSummary(tracker: Tracker): string {
    const card = tracker.card;
    if (card === null) return "";
    const unit = tracker.unit;
    if (tracker.kind === "check" && card.span === "day") return card.done ? "done today" : "not yet today";
    const label = card.label ?? "latest";
    if (card.goal !== null) return `${card.value ?? "0"} / ${withUnit(card.goal, unit)} ${label}`;
    return `${withUnit(card.value, unit)} ${label}`;
}

/**
 * Whether a check is done today, as its last dot says. `card.done` is the
 * whole period's: with a weekly goal, that is the week.
 */
export const doneToday = (card: Card | null): boolean => card?.days.at(-1)?.done === true;

/** `3 days`, `1 week`, or null when there's no streak to speak of. */
export function streakText(card: Card | null): string | null {
    const streak = card?.streak;
    if (streak === null || streak === undefined) return null;
    const unit = (n: number): string => `${n} ${streak.span}${n === 1 ? "" : "s"}`;
    return streak.best > streak.current ? `${unit(streak.current)} · best ${unit(streak.best)}` : unit(streak.current);
}

/** A dot's words, for its tooltip and screen readers. */
export function dotLabel(day: DayDot, unit: string | null): string {
    const [y, m, d] = day.date.split("-").map(Number);
    const when = new Date(Date.UTC(y, m - 1, d)).toLocaleDateString(undefined, {weekday: "short", month: "short", day: "numeric", timeZone: "UTC"});
    if (day.rest && !day.done) return `${when}: rest day`;
    if (day.value === null) return `${when}: nothing logged`;
    return `${when}: ${withUnit(day.value, unit)}${day.done ? ", done" : ""}`;
}

/** The local date `offset` days from `today` (YYYY-MM-DD in, YYYY-MM-DD out). */
export function shiftDate(today: string, offset: number): string {
    const [y, m, d] = today.split("-").map(Number);
    const date = new Date(y, m - 1, d + offset);
    const pad = (n: number): string => String(n).padStart(2, "0");
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** Selected tag chips as the log request sends them. */
export function chosenTags(chosen: Record<string, string>): {name: string; value: string}[] {
    return Object.entries(chosen)
        .filter(([, value]) => value !== "")
        .map(([name, value]) => ({name, value}));
}

/** Toggle `value` of chip `name`: picking the chosen one again clears it. */
export function toggleChip(chosen: Record<string, string>, name: string, value: string): Record<string, string> {
    const next = {...chosen};
    if (next[name] === value) delete next[name];
    else next[name] = value;
    return next;
}

/** The chips a card offers, values capped. */
export function cardChips(chips: Chip[], max = 4): Chip[] {
    return chips.map((chip) => ({name: chip.name, values: chip.values.slice(0, max)}));
}

/** What the value field's placeholder says for a kind. */
export function placeholderFor(tracker: Tracker): string {
    switch (tracker.kind) {
        case "duration":
            return "45m, 1.5h, 9:00-10:30";
        case "score":
            return tracker.scale === null ? "score" : tracker.scale;
        case "level":
            return tracker.unit === null ? "reading" : `reading (${tracker.unit})`;
        default:
            return tracker.unit === null ? "value" : tracker.unit;
    }
}

/** Quick log completion: trackers whose name or leaf starts with the last word typed. */
export function completions(line: string, names: readonly {account: string; leaf: string}[], max = 6): string[] {
    const words = line.split(/\s+/);
    const last = (words.at(-1) ?? "").toLowerCase();
    // Nothing typed yet, or a number: nothing to complete.
    if (last === "" || /^[\d.]/.test(last)) return [];
    const found = names
        .filter((n) => n.account.toLowerCase().startsWith(last) || n.leaf.toLowerCase().startsWith(last))
        .map((n) => (n.account.toLowerCase().startsWith(last) ? n.account : n.leaf))
        .filter((name) => name.toLowerCase() !== last);
    // One account may be tracked in several journals.
    return [...new Set(found)].slice(0, max);
}

/** `line` with its last word replaced by `word`, and a space. */
export function complete(line: string, word: string): string {
    const at = line.search(/\S+$/);
    return `${at < 0 ? line : line.slice(0, at)}${word} `;
}

/** Where an entry made from included CSV data came from; `null` for one written in the books. */
export const csvNote = (entry: Entry): string | null =>
    entry.rules === null
        ? null
        : `From line ${entry.line} of ${entry.file}, by the rules in ${entry.rules}. It is read-only here: change either file to change it.`;

/** Why an entry can't be marked as a template; `null` when it can: it needs a header of its own, in a journal. */
export const noTemplate = (entry: Entry): string | null => {
    if (/\.(timedot|timeclock)$/i.test(entry.file)) return "An entry in a time file can't be a template; pick a journal entry.";
    if (entry.rules !== null) return "An entry from CSV data can't be a template; pick a journal entry.";
    return null;
};

/** The accounts a new tracker in `journal` may be made from: its own, but for those declared as trackers. */
export function newTrackerAccounts(accounts: readonly EntryAccount[], trackers: readonly Tracker[], journal: string): string[] {
    const taken = new Set(trackers.filter((t) => t.source === "declared" && t.journal === journal).map((t) => t.account));
    const own = accounts.filter((a) => (journal === "" || a.journal === journal) && !taken.has(a.account));
    return [...new Set(own.map((a) => a.account))];
}
