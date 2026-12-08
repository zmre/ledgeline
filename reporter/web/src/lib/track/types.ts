// The Track routes' shapes (ledgeline-reporter's `app/track`, plan 57 §6).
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

export interface QuickPreview {
    journal: string;
    tracker: string;
    kind: TrackerKind;
    unit: string | null;
    value: string;
    date: string;
    tags: {name: string; value: string}[];
    note: string;
}

export interface Entry {
    date: string;
    value: string | null;
    unit: string;
    note: string;
    tags: {name: string; value: string}[];
    file: string;
    line: number;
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

export function isDetail(v: unknown): v is Detail {
    return isObject(v) && isTracker(v.tracker) && Array.isArray(v.entries) && Array.isArray(v.blocks) && isString(v.report);
}
