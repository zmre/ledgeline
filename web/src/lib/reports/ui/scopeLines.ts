// The lines only a filtered report has: what its accounts held before the
// books began, and what moved between them and everything else. Without them
// a slice of the books couldn't add up, so each is named and explained.

export interface ScopeLine {
    readonly title: string;
    /** What the (i) beside it says. */
    readonly text: string;
}

export const STARTING_BALANCES: ScopeLine = {title: "Starting balances", text: "What these accounts held when the books began."};

export const FROM_THE_REST: ScopeLine = {
    title: "From the rest of your books",
    text: "Money that moved between what you are showing and everything else. Paid in is positive, taken out is negative.",
};

/** The explanation of the balance sheet line titled `title`, or null for one that needs none. */
export const scopeLineHelp = (title: string): string | null => [STARTING_BALANCES, FROM_THE_REST].find((line) => line.title === title)?.text ?? null;
