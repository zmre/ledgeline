// Slides: MBR's deck lays each slide out at a fixed size
// (960 × 700 by default) and scales the whole deck to the window, so a
// block taller or wider than its slide is cut off, and Reveal keeps the
// wheel and the arrows, so it can't scroll. Shrink each block on the
// current slide (CSS `zoom`) until the slide fits.
//
// The other way too: a chart drawn at its page height (a 240px pie) sits
// small on a 700px slide. The charts on the present slide are drawn again,
// taller, sharing the height the slide has to spare (`slideHeights`).

import type {BlockView} from "./blocks";

/** The part of Reveal's API this uses. */
interface RevealApi {
    on?: (event: string, run: () => void) => void;
    layout?: () => void;
    getConfig?: () => {width?: number | string; height?: number | string};
    configure?: (size: SlideSize) => void;
}

export interface SlideSize {
    width: number;
    height: number;
}

/** MBR's slide, and the smallest it is shown before a phone gets its own. */
const SLIDE: SlideSize = {width: 960, height: 700};
const MIN_SCALE = 0.7;

/**
 * The size to lay slides out at in a `width` × `height` screen: MBR's, unless
 * that would be scaled down past reading (a phone, either way up). Then the
 * screen's own.
 */
export function slideSize(width: number, height: number): SlideSize {
    const scale = Math.min(width / SLIDE.width, height / SLIDE.height);
    return scale >= MIN_SCALE || width <= 0 || height <= 0 ? SLIDE : {width, height};
}

const MIN_ZOOM = 0.3;

/** Chart kinds drawn to a height, which a slide's spare room can grow. */
const GROWABLE = new Set(["pie", "bars", "line"]);

function growable(svg: SVGSVGElement): boolean {
    return (svg.getAttribute("data-kind") ?? "").split(/[^a-z]+/).some((kind) => GROWABLE.has(kind));
}

function presentSlide(doc: Document): {slides: HTMLElement; section: HTMLElement} | null {
    const slides = doc.querySelector<HTMLElement>(".reveal .slides");
    const section = slides?.querySelector<HTMLElement>("section.present:not(.stack), section.stack > section.present");
    return slides == null || section == null ? null : {slides, section};
}

/**
 * The heights the charts on the present slide should be drawn at so they
 * fill it, by ordinal, or null when none changes by 8px or more. The slide's
 * spare height is shared evenly between its charts; a slide that already
 * had to shrink (or has no room) grows nothing. Like `fillTargets`, a CSS
 * pixel is corrected to an SVG unit by the drawn/shown ratio.
 */
export function slideHeights(doc: Document, views: readonly BlockView[], current: readonly number[]): number[] | null {
    const present = presentSlide(doc);
    if (present === null) return null;
    const {slides, section} = present;
    const charts = views.flatMap((view) => {
        const svg = view.body.querySelector("svg");
        if (svg === null || !section.contains(view.root) || !growable(svg)) return [];
        // Shrunk to fit already: no room to grow into.
        if ((svg.closest<HTMLElement>(".lr-content")?.style.zoom || "1") !== "1") return [];
        const drawn = Number(svg.getAttribute("height") ?? "0");
        const shown = svg.getBoundingClientRect().height;
        return drawn > 0 && shown > 0 ? [{ordinal: view.ordinal, drawn, ratio: drawn / shown}] : [];
    });
    if (charts.length === 0) return null;
    const spare = slides.offsetHeight - section.scrollHeight;
    if (spare < 8) return null;
    const share = spare / charts.length;
    const next = [...current];
    let changed = false;
    for (const chart of charts) {
        const target = Math.round(chart.drawn + share * chart.ratio);
        if (Math.abs(target - (next[chart.ordinal] ?? 0)) < 8) continue;
        while (next.length < chart.ordinal) next.push(0);
        next[chart.ordinal] = target;
        changed = true;
    }
    return changed ? next : null;
}

function revealOf(win: Window): RevealApi | undefined {
    return (win as unknown as {Reveal?: RevealApi}).Reveal;
}

/** Shrink the blocks on the present slide until it fits its slide; true when anything changed. */
export function fitSlide(doc: Document): boolean {
    const present = presentSlide(doc);
    if (present === null) return false;
    const {slides, section} = present;
    const contents = [...section.querySelectorAll<HTMLElement>(".lr-content")];
    if (contents.length === 0) return false;
    const before = contents.map((c) => c.style.zoom);
    for (const c of contents) c.style.zoom = "";
    const height = slides.offsetHeight;
    // Wide: each block to its own width.
    const zooms = contents.map((c) => (c.scrollWidth > c.clientWidth + 1 ? Math.max(MIN_ZOOM, c.clientWidth / c.scrollWidth) : 1));
    const apply = () => contents.forEach((c, i) => (c.style.zoom = zooms[i] < 1 ? String(zooms[i]) : ""));
    apply();
    // Tall: shrink them all until the slide fits (headings and prose don't shrink, so a few rounds).
    for (let round = 0; round < 6 && height > 0 && section.scrollHeight > height + 1; round++) {
        const ratio = height / section.scrollHeight;
        for (let i = 0; i < zooms.length; i++) zooms[i] = Math.max(MIN_ZOOM, zooms[i] * ratio * 0.98);
        apply();
        if (zooms.every((z) => z <= MIN_ZOOM)) break;
    }
    return contents.some((c, i) => c.style.zoom !== before[i]);
}

/**
 * Fit the present slide now and whenever the deck shows another one, then
 * call `shown` so the page can grow that slide's charts into its spare room.
 */
export function watchSlides(win: Window, shown: () => void = () => undefined): () => void {
    const doc = win.document;
    const fit = (): void => {
        if (fitSlide(doc)) revealOf(win)?.layout?.();
    };
    const fitAndGrow = (): void => {
        size();
        fit();
        shown();
    };
    // Only on a touch screen: in a small desktop window a slide stays a
    // small picture of itself.
    const touch = win.matchMedia?.("(hover: none)").matches === true;
    const size = (): void => {
        const reveal = revealOf(win);
        const at = reveal?.getConfig?.();
        if (!touch || at === undefined) return;
        const style = win.getComputedStyle(doc.documentElement);
        const across = win.innerWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
        const down = win.innerHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
        const next = slideSize(Math.round(across), Math.round(down));
        if (at.width !== next.width || at.height !== next.height) reveal?.configure?.(next);
    };
    let hooked = false;
    const hook = (): boolean => {
        const reveal = revealOf(win);
        if (hooked || reveal?.on === undefined) return hooked;
        hooked = true;
        for (const event of ["ready", "slidechanged", "resize"]) reveal.on(event, () => win.requestAnimationFrame(fitAndGrow));
        return true;
    };
    // Reveal may start after the widget does.
    // MBR builds the deck after the widget starts: wait for Reveal.
    if (!hook()) {
        let tries = 0;
        const timer = win.setInterval(() => {
            if (hook() || ++tries > 40) win.clearInterval(timer);
            if (hooked) fitAndGrow();
        }, 250);
    }
    return fit;
}
