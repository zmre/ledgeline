/** `YYYY-MM-DD` of `now` from its local parts (never via UTC, nor `new Date("YYYY-MM-DD")`, which parses as UTC). */
export function localToday(now: Date = new Date()): string {
    const pad = (n: number): string => String(n).padStart(2, "0");
    return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}
