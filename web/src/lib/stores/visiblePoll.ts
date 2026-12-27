// "Check again every few seconds while someone can see the answer, and at once
// when they come back to it."
//
// The one shape every "did the disk change behind our back?" check here takes.
// It began as the journal's live-update loop (`startPolling`) and was
// lifted out when the Projections tab needed the same thing for its open
// scenario file, which the engine's journal watcher does not watch (a scenario
// is by definition a file the main journal does not include).
//
// Two return signals, because they mean different things in the desktop app:
//
//  - `visibilitychange` → visible: the window was minimized or the tab hidden.
//  - `focus`: the window was VISIBLE all along, but the user was typing in
//    another program — their editor, which is exactly when a file changes. A
//    visible-but-unfocused window never fires `visibilitychange`.
//
// Polling stops while hidden; `run` is expected to be cheap and to dedup its
// own concurrent calls.

/** Call `run` every `intervalMs` while the document is visible, and immediately on return. Returns a stop function. */
export function pollWhileVisible(run: () => void, intervalMs: number): () => void {
    let timer: ReturnType<typeof setInterval> | null = null;
    const start = (): void => {
        timer ??= setInterval(run, intervalMs);
    };
    const stop = (): void => {
        if (timer !== null) {
            clearInterval(timer);
            timer = null;
        }
    };
    const onVisibilityChange = (): void => {
        if (document.visibilityState === "hidden") {
            stop();
        } else {
            run();
            start();
        }
    };
    const onFocus = (): void => run();
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("focus", onFocus);
    start();
    return () => {
        stop();
        document.removeEventListener("visibilitychange", onVisibilityChange);
        window.removeEventListener("focus", onFocus);
    };
}

/** How long a failed background read waits before it is asked again, if nobody comes back to the window first. */
const RETRY_MS = 60_000;

/** One pending retry of a background read. */
export interface Retry {
    /** Run `run` on the next return to the window, and every minute while it is visible, until `disarm`. */
    arm(run: () => void): void;
    disarm(): void;
}

/**
 * For a read keyed on something that may not change for days, such as the
 * journal's generation: a failure is asked again when somebody is looking,
 * never at once, so an engine that keeps failing is not asked in a loop.
 */
export function createRetry(): Retry {
    let stop: (() => void) | null = null;
    const disarm = (): void => {
        stop?.();
        stop = null;
    };
    return {
        arm(run) {
            disarm();
            stop = pollWhileVisible(run, RETRY_MS);
        },
        disarm,
    };
}
