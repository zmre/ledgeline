// The shell's state (plan 58 A): the Browse and Problems drawers, and where
// Settings goes back to. Kept out of app.svelte.ts so the shell's edits to
// that shared file stay small.

export class ShellState {
    /** The Browse drawer (U4), open on `folder` (`""`: every report), or closed. */
    browse = $state<{folder: string} | null>(null);
    /** The Problems drawer (U14). */
    problemsOpen = $state(false);
    /** The top bar, the options bar and the + button hidden: the page alone (a wall dashboard, slides). */
    chromeHidden = $state(false);
    /** The tab URL's query Settings returns to (`?tab=reports&report=…`). */
    returnTo = $state("");

    openBrowse(folder = ""): void {
        this.problemsOpen = false;
        this.browse = {folder};
    }

    /** Whether one of the shell's drawers is open (they hold the keys while they are). */
    get drawerOpen(): boolean {
        return this.browse !== null || this.problemsOpen;
    }
}

export const shell = new ShellState();
