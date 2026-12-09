// Slides (plan 58 U8): MBR's deck lays each slide out at a fixed size
// (960 × 700 by default) and scales the whole deck to the window, so a
// block taller or wider than its slide is cut off, and Reveal keeps the
// wheel and the arrows, so it can't scroll. Shrink each block on the
// current slide (CSS `zoom`) until the slide fits.

/** The part of Reveal's API this uses. */
interface RevealApi {
    on?: (event: string, run: () => void) => void;
    layout?: () => void;
    getConfig?: () => {height?: number | string};
}

const MIN_ZOOM = 0.3;

function revealOf(win: Window): RevealApi | undefined {
    return (win as unknown as {Reveal?: RevealApi}).Reveal;
}

/** Shrink the blocks on the present slide until it fits its slide; true when anything changed. */
export function fitSlide(doc: Document): boolean {
    const slides = doc.querySelector<HTMLElement>(".reveal .slides");
    const section = slides?.querySelector<HTMLElement>("section.present:not(.stack), section.stack > section.present");
    if (slides == null || section == null) return false;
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

/** Fit the present slide now and whenever the deck shows another one. */
export function watchSlides(win: Window): () => void {
    const doc = win.document;
    const fit = (): void => {
        if (fitSlide(doc)) revealOf(win)?.layout?.();
    };
    let hooked = false;
    const hook = (): boolean => {
        const reveal = revealOf(win);
        if (hooked || reveal?.on === undefined) return hooked;
        hooked = true;
        for (const event of ["ready", "slidechanged", "resize"]) reveal.on(event, () => win.requestAnimationFrame(fit));
        return true;
    };
    // Reveal may start after the widget does.
    // MBR builds the deck after the widget starts: wait for Reveal.
    if (!hook()) {
        let tries = 0;
        const timer = win.setInterval(() => {
            if (hook() || ++tries > 40) win.clearInterval(timer);
            if (hooked) fit();
        }, 250);
    }
    return fit;
}
