// Slides that advance on their own (plan 58 U8 follow-up): Reporter's
// widget, not MBR, plays the deck. A small play/pause button sits in the
// corner of the slides, and the `a` key (the app's `slides-play` action,
// listed in `?`) does the same. Frontmatter `slide-advance: N` sets the
// interval in seconds and starts the deck playing; without it the deck
// starts paused and plays every DEFAULT_SECONDS. Playing loops back to the
// first slide after the last; any navigation of the user's own (arrows,
// space, a click on Reveal's controls) pauses it. The button is hidden in
// print, and export mode never builds it.

/** The part of Reveal's API the player uses. */
export interface RevealDeck {
    on?: (event: string, run: () => void) => void;
    next?: () => void;
    slide?: (h: number, v?: number, f?: number) => void;
    isLastSlide?: () => boolean;
    availableFragments?: () => {prev: boolean; next: boolean};
    isReady?: () => boolean;
}

/** The interval when the report doesn't set one, in seconds. */
export const DEFAULT_SECONDS = 10;

/** `slide-advance:` as the frontmatter has it: seconds (1–3600), else null (off, absent or bad). */
export function slideAdvance(value: unknown): number | null {
    const n = typeof value === "number" ? value : typeof value === "string" && /^\s*\d+\s*$/.test(value) ? Number(value) : NaN;
    return Number.isInteger(n) && n >= 1 && n <= 3600 ? n : null;
}

export interface Timers {
    set: (run: () => void, ms: number) => number;
    clear: (handle: number) => void;
}

/** The player: the deck, its interval and its play state. Pure enough for tests (timers injected). */
export class Slideshow {
    playing = false;
    readonly seconds: number;
    #deck: RevealDeck;
    #timers: Timers;
    #timer: number | null = null;
    /** True while the player itself moves the deck, so its own slide changes don't pause it. */
    #advancing = false;
    #listeners: ((playing: boolean) => void)[] = [];

    constructor(deck: RevealDeck, seconds: number | null, timers: Timers) {
        this.#deck = deck;
        this.#timers = timers;
        this.seconds = seconds ?? DEFAULT_SECONDS;
        // The user moving the deck pauses it; the player's own steps don't.
        for (const event of ["slidechanged", "fragmentshown", "fragmenthidden", "overviewshown"]) {
            deck.on?.(event, () => {
                if (!this.#advancing && this.playing) this.pause();
            });
        }
    }

    onChange(listener: (playing: boolean) => void): void {
        this.#listeners.push(listener);
    }

    play(): void {
        if (this.playing) return;
        this.playing = true;
        this.#schedule();
        this.#notify();
    }

    pause(): void {
        if (!this.playing) return;
        this.playing = false;
        if (this.#timer !== null) this.#timers.clear(this.#timer);
        this.#timer = null;
        this.#notify();
    }

    toggle(): void {
        if (this.playing) this.pause();
        else this.play();
    }

    /** One step: the next fragment or slide, or back to the first after the last. */
    step(): void {
        this.#advancing = true;
        try {
            const atEnd = this.#deck.isLastSlide?.() === true && this.#deck.availableFragments?.().next !== true;
            if (atEnd) this.#deck.slide?.(0, 0, -1);
            else this.#deck.next?.();
        } finally {
            this.#advancing = false;
        }
    }

    #schedule(): void {
        if (this.#timer !== null) this.#timers.clear(this.#timer);
        this.#timer = this.#timers.set(() => {
            this.#timer = null;
            if (!this.playing) return;
            this.step();
            this.#schedule();
        }, this.seconds * 1000);
    }

    #notify(): void {
        for (const listener of this.#listeners) listener(this.playing);
    }
}

const PLAY = "▶";
const PAUSE = "❚❚";

/** The play/pause button, kept in step with `show`. */
export function slideshowButton(doc: Document, show: Slideshow): HTMLButtonElement {
    const button = doc.createElement("button");
    button.type = "button";
    button.className = "lr-slideshow";
    button.setAttribute("data-testid", "slideshow");
    const update = (playing: boolean): void => {
        button.textContent = `${playing ? PAUSE : PLAY} ${show.seconds}s`;
        button.setAttribute("aria-pressed", String(playing));
        const label = `${playing ? "Pause" : "Play"} the slides, every ${show.seconds} seconds (a)`;
        button.setAttribute("aria-label", label);
        button.title = label;
    };
    update(show.playing);
    show.onChange(update);
    button.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation();
        show.toggle();
        button.blur();
    });
    return button;
}

/**
 * Start the player once Reveal is up (it may start after the widget does).
 * `seconds`: the report's `slide-advance`, which also starts it playing.
 * Calls `ready` with the player; nothing happens on a page without slides.
 */
export function watchSlideshow(win: Window, seconds: number | null, ready: (show: Slideshow) => void): void {
    const doc = win.document;
    // MBR builds the deck (`.reveal`) after the widget starts, so this
    // waits for it rather than looking once.
    const timers: Timers = {set: (run, ms) => win.setTimeout(run, ms), clear: (h) => win.clearTimeout(h)};
    const tryStart = (): boolean => {
        const deck = (win as unknown as {Reveal?: RevealDeck}).Reveal;
        const host = doc.querySelector(".reveal");
        if (deck?.next === undefined || deck.isReady?.() === false || host === null) return false;
        const show = new Slideshow(deck, seconds, timers);
        host.append(slideshowButton(doc, show));
        ready(show);
        if (seconds !== null) show.play();
        return true;
    };
    if (tryStart()) return;
    let tries = 0;
    const timer = win.setInterval(() => {
        if (tryStart() || ++tries > 40) win.clearInterval(timer);
    }, 250);
}
