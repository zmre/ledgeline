// How wide a chart drawn by the engine should be: its box's width, once the
// box has stopped changing size.

/** What to draw at before there is a box to measure (or a DOM that measures none). */
const FALLBACK_PX = 900;
const SETTLE_MS = 200;

/** Follow `box`'s width (a `bind:this`, so null once it is gone). `px` is 0 until there is a box. */
export function measuredWidth(box: () => HTMLElement | null | undefined): {readonly px: number} {
    let px = $state(0);
    $effect(() => {
        const element = box();
        if (element === undefined || element === null) return;
        const measure = (): void => {
            // Taken out of the page: the last width stands.
            if (element.isConnected) px = Math.round(element.clientWidth) || FALLBACK_PX;
        };
        measure();
        if (typeof ResizeObserver === "undefined") return;
        let timer: ReturnType<typeof setTimeout> | undefined;
        const observer = new ResizeObserver(() => {
            clearTimeout(timer);
            timer = setTimeout(measure, SETTLE_MS);
        });
        observer.observe(element);
        return () => {
            clearTimeout(timer);
            observer.disconnect();
        };
    });
    return {
        get px() {
            return px;
        },
    };
}
