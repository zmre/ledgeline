// Keys on buttons that write.

/** A key held down presses a focused button again and again; only the first press counts. */
export function ignoreRepeats(event: KeyboardEvent): void {
    if (event.repeat && (event.key === "Enter" || event.key === " ")) event.preventDefault();
}
