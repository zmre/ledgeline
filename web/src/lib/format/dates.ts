// Short calendar dates for lists and cards, with the year shown whenever it
// is not the current one, so a date never reads as this year's when it isn't.
//
// One style everywhere: "Nov 17" in the current year, "Nov 17, 2025" in any
// other. Dates are ISO `YYYY-MM-DD` strings read as calendar dates: nothing
// here goes through a `Date`, so no time zone can shift a day.
//
// A list sorted by date can instead group its rows under a year bar
// (`yearRuns` + `YearBar.svelte`) and keep each row's date short.

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] as const;

/** The pieces of `YYYY-MM-DD`, or null when it is not one. */
function parts(iso: string): {year: string; month: number; day: number} | null {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
    if (match === null) return null;
    const month = Number(match[2]);
    const day = Number(match[3]);
    if (month < 1 || month > 12 || day < 1 || day > 31) return null;
    return {year: match[1] ?? "", month, day};
}

/** `2026-11-17` → "Nov 17". Anything that is not an ISO date comes back as given. */
export function dayMonth(iso: string): string {
    const date = parts(iso);
    return date === null ? iso : `${MONTHS[date.month - 1]} ${date.day}`;
}

/** `2025-11-17` → "Nov 17, 2025". Anything that is not an ISO date comes back as given. */
export function dayMonthYear(iso: string): string {
    const date = parts(iso);
    return date === null ? iso : `${MONTHS[date.month - 1]} ${date.day}, ${date.year}`;
}

/** The year of an ISO date (`"2025"`), or null when it is not one. */
export function yearOf(iso: string): string | null {
    return parts(iso)?.year ?? null;
}

/**
 * "Nov 17" when `iso` falls in `today`'s year, else "Nov 17, 2025".
 *
 * @param today The local date, `YYYY-MM-DD` (`localToday()`).
 */
export function shortDay(iso: string, today: string): string {
    const year = yearOf(iso);
    return year === null || year === today.slice(0, 4) ? dayMonth(iso) : dayMonthYear(iso);
}

/** `2025-11` → "Nov" in `today`'s year, else "Nov 2025". Anything that is not `YYYY-MM` comes back as given. */
export function shortMonth(month: string, today: string): string {
    const match = /^(\d{4})-(\d{2})$/.exec(month);
    const name = match === null ? undefined : MONTHS[Number(match[2]) - 1];
    if (match === null || name === undefined) return month;
    return match[1] === today.slice(0, 4) ? name : `${name} ${match[1]}`;
}

/** A run of consecutive list items sharing one year. */
export interface YearRun<T> {
    /** The year to show above the run, or null when no bar is needed. */
    readonly year: string | null;
    readonly items: readonly T[];
}

/**
 * Group a date-sorted list into runs of consecutive items with the same year,
 * for a year bar above each run.
 *
 * When every item falls in `today`'s year there is nothing to say: one run
 * with `year: null`, so the list renders exactly as it would without bars.
 * Runs follow the list's own order (ascending or descending); an item whose
 * date has no year joins the run it sits in.
 */
export function yearRuns<T>(items: readonly T[], dateOf: (item: T) => string, today: string): YearRun<T>[] {
    if (items.length === 0) return [];
    const current = today.slice(0, 4);
    if (items.every((item) => (yearOf(dateOf(item)) ?? current) === current)) return [{year: null, items}];
    const runs: {year: string; items: T[]}[] = [];
    for (const item of items) {
        const year = yearOf(dateOf(item)) ?? runs.at(-1)?.year ?? current;
        const last = runs.at(-1);
        if (last !== undefined && last.year === year) last.items.push(item);
        else runs.push({year, items: [item]});
    }
    return runs;
}
