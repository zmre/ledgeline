// The Track routes' shapes (ledgeline-reporter's `app/track`).
// Numbers are exact decimal strings, as the books write them.

import type {BlockResult} from "#lib/types.js";

export type TrackerKind = "sum" | "level" | "check" | "duration" | "score" | "money";

export const KINDS: readonly TrackerKind[] = ["sum", "level", "check", "duration", "score", "money"];

/** What each kind counts, in a few words (the New tracker flow). */
export const KIND_HINTS: Record<TrackerKind, string> = {
    sum: "a quantity added up per period (miles, pages)",
    level: "a reading that goes up and down (weight)",
    check: "done or not, once a day (floss, meditate)",
    duration: "time spent (hours, 45m, 9:00-10:30)",
    score: "a rating you average (mood 1-5)",
    money: "spending from an account (set from: in Accounts)",
};

export const GOAL_PERIODS = ["daily", "every weekday", "weekly", "monthly", "quarterly", "yearly"] as const;
export type GoalPeriodWord = (typeof GOAL_PERIODS)[number];

export interface Chip {
    name: string;
    values: string[];
}

export interface Goal {
    period: string;
    editable: boolean;
    amount: string;
    unit: string | null;
}

export interface DayDot {
    date: string;
    value: string | null;
    done: boolean;
    rest: boolean;
}

export interface Card {
    span: string | null;
    label: string | null;
    start: string | null;
    end: string | null;
    value: string | null;
    goal: string | null;
    goalPeriod: string | null;
    done: boolean;
    today: string | null;
    last: string | null;
    streak: {current: number; best: number; span: string} | null;
    days: DayDot[];
}

export interface Tracker {
    journal: string;
    /** What to call that journal, when another tracks the same account. */
    place?: string | null;
    account: string;
    leaf: string;
    kind: TrackerKind;
    unit: string | null;
    source: "declared" | "inherited" | "inferred";
    sourceNote: string | null;
    better: "up" | "down" | null;
    scale: string | null;
    from: string | null;
    missingCommodity: string | null;
    chips: Chip[];
    goals: Goal[];
    goalWarning: string | null;
    target: {value: string; note: string} | null;
    card: Card | null;
    entries: number;
}

export interface TrackList {
    journals: string[];
    today: string;
    autoSort: boolean;
    trackers: Tracker[];
    warnings: string[];
}

export interface Logged {
    account: string;
    file: string;
    why: string;
    text: string;
    moved: number;
    undeclaredCommodity: string | null;
    undo: string | null;
    date: string;
}

/** A tracker line, read back. */
export interface TrackerPreview {
    type: "tracker";
    journal: string;
    /** What to call that journal, when the folder has several. */
    place?: string | null;
    tracker: string;
    kind: TrackerKind;
    unit: string | null;
    value: string;
    date: string;
    tags: {name: string; value: string}[];
    note: string;
}

/** A money line, read back: the entry exactly as it will be written. */
export interface MoneyPreview {
    type: "money";
    journal: string;
    /** What to call that journal, when the folder has several. */
    place?: string | null;
    to: string;
    from: string;
    /** As the books style it: `$5`. */
    amount: string;
    commodity: string;
    date: string;
    tags: {name: string; value: string}[];
    note: string;
    /** The transaction's text. */
    text: string;
}

export type QuickPreview = TrackerPreview | MoneyPreview;

/** A money word that names several accounts: pick one. */
export interface QuickAsk {
    journal: string;
    word: string;
    candidates: string[];
}

/** One of the journals a line could go to. */
export interface QuickPlace {
    journal: string;
    name: string;
}

export interface QuickAnswer {
    preview?: QuickPreview;
    ask?: QuickAsk;
    /** Several journals can take the line: pick one. */
    which?: QuickPlace[];
    logged?: Logged;
}

/**
 * A quick-log favourite: a tracker, or a money pair (`from`), and the commodity a bare number is in;
 * or an entry template by name (its account is empty).
 */
export interface Favourite {
    account: string;
    from: string | null;
    commodity: string | null;
    template?: string | null;
    /** The journal it is in: the same account may be in several. */
    journal?: string | null;
}

/** One of the logger's ten slots: 1–5 pinned, 6–0 the trackers logged most recently. */
export interface Slot extends Favourite {
    /** Its digit: `⌘⌥key`. */
    key: number;
    kind: "pinned" | "recent";
    journal: string | null;
    /** What to call that journal, when another has the same account. */
    place?: string | null;
    trackerKind: TrackerKind | null;
    /** The template it names, or null. */
    template: string | null;
    /** Its account (or pair, or template) isn't in the books. */
    missing: boolean;
}

/** One row of a template: its amount is only a hint. */
export interface TemplateRow {
    account: string;
    amount: string | null;
    commodity: string | null;
    level: boolean;
    real: boolean;
}

/** A transaction tagged `template:NAME`. Every text comes from the books: shown as text. */
export interface Template {
    journal: string;
    name: string;
    date: string;
    description: string;
    tags: {name: string; value: string}[];
    rows: TemplateRow[];
    file: string;
    line: number;
    lastUsed: string | null;
}

/** An account full entry offers, and the commodity a new row in it starts with. */
export interface EntryAccount {
    journal: string;
    account: string;
    unit: string | null;
}

/** Full entry's data: `GET /api/track/templates`. */
export interface EntryData {
    templates: Template[];
    accounts: EntryAccount[];
    /** Each journal's commodities, the most used first. */
    commodities: {journal: string; names: string[]}[];
    warnings: string[];
}

/** A full entry read back: the transaction exactly as it will be written, and where. */
export interface EntryPreview {
    journal: string;
    file: string;
    why: string;
    date: string;
    text: string;
}

export interface EntryAnswer {
    preview: EntryPreview;
    logged?: Logged;
}

export interface Entry {
    date: string;
    value: string | null;
    unit: string;
    note: string;
    tags: {name: string; value: string}[];
    file: string;
    line: number;
    /** The rules file that made it, for an entry from included CSV data (read-only). */
    rules: string | null;
}

export type Interval = "D" | "W" | "M" | "Y";

export interface DetailBlock extends BlockResult {
    title: string;
}

export interface Detail {
    tracker: Tracker;
    interval: Interval;
    entries: Entry[];
    blocks: DetailBlock[];
    notice: string | null;
    report: string;
    name: string;
}

export interface NewTrackerResult {
    journal: string;
    account: string;
    missingCommodity: string | null;
    goal: {file?: string; warning?: string | null; error?: string} | null;
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isString = (v: unknown): v is string => typeof v === "string";

export function isTracker(v: unknown): v is Tracker {
    return isObject(v) && isString(v.account) && isString(v.kind) && Array.isArray(v.chips) && Array.isArray(v.goals);
}

export function isTrackList(v: unknown): v is TrackList {
    return isObject(v) && Array.isArray(v.journals) && Array.isArray(v.trackers) && v.trackers.every(isTracker);
}

export function isLogged(v: unknown): v is Logged {
    return isObject(v) && isString(v.account) && isString(v.file) && isString(v.text);
}

export function isQuickAnswer(v: unknown): v is QuickAnswer {
    return isObject(v) && (isObject(v.preview) || isObject(v.ask) || Array.isArray(v.which));
}

export function isEntryData(v: unknown): v is EntryData {
    return (
        isObject(v) &&
        Array.isArray(v.templates) &&
        Array.isArray(v.accounts) &&
        Array.isArray(v.commodities) &&
        v.templates.every((t) => isObject(t) && isString(t.name) && Array.isArray(t.rows))
    );
}

export function isEntryAnswer(v: unknown): v is EntryAnswer {
    return isObject(v) && isObject(v.preview) && isString(v.preview.text);
}

export function isSlots(v: unknown): v is {slots: Slot[]} {
    return isObject(v) && Array.isArray(v.slots) && v.slots.every((s) => isObject(s) && isString(s.account) && typeof s.key === "number");
}

export function isDetail(v: unknown): v is Detail {
    return isObject(v) && isTracker(v.tracker) && Array.isArray(v.entries) && Array.isArray(v.blocks) && isString(v.report);
}
