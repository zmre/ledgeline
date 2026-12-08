/** Today as `YYYY-MM-DD` in local time (MBR's search resolves relative date facets on it). */
export function localToday(now: Date = new Date()): string {
    const pad = (n: number): string => String(n).padStart(2, "0");
    return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/** Now, in the reader's own words (the workbook's cover sheet). */
export function localTimestamp(): string {
    return new Date().toLocaleString();
}
