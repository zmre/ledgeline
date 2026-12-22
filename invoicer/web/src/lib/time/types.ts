// Time tracking's wire types, shared by Track, the lamp, Entries
// and Accounts. They mirror invoicer-core's `time::track` structs as
// `GET /api/time/state` serialises them. Pure types: no runes, no DOM.

/** A quantity of time: exact seconds, exact hours, and the server's text (`1h 05m`). */
export interface Qty {
    seconds: number;
    hours: string;
    text: string;
}

/** Why a slot holds its account. */
export type SlotKind = "pinned" | "recent" | "other";

/** One of the ten slots: 1–9, then 0. */
export interface Slot {
    key: number;
    kind: SlotKind;
    /** None for an empty slot (or Other… with nothing chosen). */
    account: string | null;
    /** For people: `Acme Corp · tax return`. */
    label: string | null;
    /** Mine today, banked (the running timer is `TrackState.running`). */
    today: Qty;
    running: boolean;
    last_note: string | null;
    /** ISO date. */
    last_used: string | null;
}

/** A running timer, as the lamp shows it. */
export interface RunningView {
    account: string;
    label: string;
    slot: number | null;
    /** `YYYY-MM-DDTHH:MM:SS`, local. */
    since: string;
    elapsed: Qty;
    /**
     * Its person's banked time on this account today, `elapsed` not
     * included, whether or not a slot holds the account: what
     * `time.running-shows = account` counts from. The server always sends
     * it; null only in the tracker's own prediction for an account no slot
     * holds (`optimisticToggle`), until the server's answer says.
     */
    banked_today: Qty | null;
    /** The latest note on this account's line today. */
    note: string | null;
    person: string | null;
    file: string;
    format: "timedot" | "timeclock";
}

/** The long-running guard. */
export interface Guard {
    age: Qty;
    previous_day: boolean;
    /** 0: only the previous-day rule. */
    threshold_minutes: number;
    /** `YYYY-MM-DDTHH:MM:SS`, for *Stop at last activity*. */
    last_activity: string | null;
}

/** The resume hint: the most recent account and its key. */
export interface Last {
    account: string;
    label: string;
    slot: number | null;
    date: string;
}

/** One day of the week strip. */
export interface Day {
    date: string;
    total: Qty;
}

/** What setup offers before the time files exist. */
export interface SetupOffer {
    suggested_person: string | null;
    file: string;
    accounts_file: string;
    track_file: string;
    /** Time files already under the books folder, to adopt instead. */
    found: string[];
}

/** `GET /api/time/state`. */
export interface TrackState {
    configured: boolean;
    person: string | null;
    record: "timedot" | "timeclock";
    today: string;
    now: string;
    step: number;
    slots: Slot[];
    running: RunningView | null;
    others_running: RunningView[];
    guard: Guard | null;
    banked_today: Qty;
    today_total: Qty;
    last: Last | null;
    week: Day[];
    /** Hours; 0 is none. */
    weekly_target: number;
    findings: number;
    track_file: string | null;
    /** Slots 1–5 as saved (`""` for an empty pin). */
    pinned: string[];
    /** Present only when `configured` is false. */
    setup?: SetupOffer;
}
