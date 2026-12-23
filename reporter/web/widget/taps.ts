// A tap on an empty part of a report, for the iOS app's hidden controls.
// Pointer events, not `click`: WebKit on iOS sends no click for an element
// nothing listens on.

/** What a tap is for on its own: it never counts as an empty part of the page. */
const USED = "a, button, input, select, textarea, summary, label, audio, video, [role='button'], [contenteditable], .lr-tool, g.mark";

const MOVED_PX = 10;
const HELD_MS = 500;

/** Call `tapped` for every short, still, one-finger press that nothing in the page uses. */
export function watchTaps(win: Window, tapped: () => void): void {
    let start: {id: number; x: number; y: number; at: number} | null = null;
    const options = {capture: true, passive: true} as const;
    win.addEventListener(
        "pointerdown",
        (event) => {
            // A second finger is a pinch.
            start = event.isPrimary && event.button === 0 ? {id: event.pointerId, x: event.clientX, y: event.clientY, at: event.timeStamp} : null;
        },
        options
    );
    // A scroll takes the pointer over.
    win.addEventListener("pointercancel", () => (start = null), options);
    win.addEventListener(
        "pointerup",
        (event) => {
            const from = start;
            start = null;
            if (from === null || from.id !== event.pointerId || event.timeStamp - from.at > HELD_MS) return;
            if (Math.hypot(event.clientX - from.x, event.clientY - from.y) > MOVED_PX) return;
            const target = event.target as Element | null;
            if (target?.closest?.(USED) == null && (win.getSelection()?.isCollapsed ?? true)) tapped();
        },
        options
    );
}
