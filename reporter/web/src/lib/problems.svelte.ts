// The problems drawer's data (plan 58 U14): every area reports its own
// problems under a source key and replaces them wholesale on each load; the
// drawer (top bar icon with a count) lists them grouped by source. Nothing
// here renders: areas never show a warning wall of their own.

export type ProblemSeverity = "error" | "warning";

export interface ProblemFix {
    /** The button's text, e.g. "Make relative", "Choose journals…". */
    label: string;
    run: () => void | Promise<void>;
}

export interface Problem {
    /** Stable within its source (used as the list key). */
    id: string;
    severity: ProblemSeverity;
    /** One line. */
    title: string;
    /** Optional longer text (paths, the hledger message). */
    detail?: string;
    /** Root-relative file it concerns, when there is one. */
    path?: string;
    fix?: ProblemFix;
}

/** Sources in the drawer's order. Unknown sources sort after these. */
export const PROBLEM_SOURCES = ["reports", "trackers", "journals", "accounts"] as const;

class Problems {
    #bySource = $state<Record<string, Problem[]>>({});

    /** Replace a source's problems (an empty list clears it). */
    set(source: string, items: Problem[]): void {
        this.#bySource = {...this.#bySource, [source]: items};
    }

    clear(source: string): void {
        this.set(source, []);
    }

    get bySource(): Readonly<Record<string, Problem[]>> {
        return this.#bySource;
    }

    get count(): number {
        return Object.values(this.#bySource).reduce((n, items) => n + items.length, 0);
    }

    get errors(): number {
        return Object.values(this.#bySource).reduce((n, items) => n + items.filter((p) => p.severity === "error").length, 0);
    }
}

export const problems = new Problems();
