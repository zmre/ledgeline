// Keyboard and pointer reading of a chart's marks: the
// renderer gives every mark `role="img" tabindex="-1" aria-label` and
// `data-series/x/value/label`. Arrow keys move a roving focus across them;
// the focused or hovered mark shows a tooltip and a crosshair.

/** One mark of a chart: which series, where along the axis, and its value as written. */
export interface MarkRef {
    series: string;
    x: string;
    value: string;
}

export const MARK_SELECTOR = "g.mark";

export function marksOf(svg: Element): Element[] {
    return Array.from(svg.querySelectorAll(MARK_SELECTOR));
}

/** The mark an arrow key moves to: ←/↑ back, →/↓ on, Home/End to the ends. Null for other keys. */
export function nextMarkIndex(current: number, key: string, count: number): number | null {
    if (count === 0) return null;
    switch (key) {
        case "ArrowRight":
        case "ArrowDown":
            return current < 0 ? 0 : Math.min(count - 1, current + 1);
        case "ArrowLeft":
        case "ArrowUp":
            return current < 0 ? count - 1 : Math.max(0, current - 1);
        case "Home":
            return 0;
        case "End":
            return count - 1;
        default:
            return null;
    }
}

/** Focus mark `index` (roving tabindex: only it is tabbable). */
export function focusMark(marks: readonly Element[], index: number): void {
    marks.forEach((mark, i) => mark.setAttribute("tabindex", i === index ? "0" : "-1"));
    const target = marks[index] as unknown as {focus?: () => void} | undefined;
    target?.focus?.();
}

export function markRef(mark: Element): MarkRef {
    return {series: mark.getAttribute("data-series") ?? "", x: mark.getAttribute("data-x") ?? "", value: mark.getAttribute("data-value") ?? ""};
}

/** The tooltip's text: the renderer's label, else series · x: value. */
export function tooltipText(mark: Element): string {
    const label = mark.getAttribute("data-label") ?? mark.getAttribute("aria-label");
    if (label !== null && label !== "") return label;
    const {series, x, value} = markRef(mark);
    return [series, x].filter((s) => s !== "").join(" · ") + (value === "" ? "" : `: ${value}`);
}
