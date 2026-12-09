// Slides that advance on their own (slideshow.ts), over a stand-in Reveal.
import {describe, expect, it} from "vitest";
import {hostMessage} from "../src/lib/protocol";
import {pageInfo} from "./page";
import {DEFAULT_SECONDS, Slideshow, slideAdvance, slideshowButton, type RevealDeck, type Timers} from "./slideshow";

/** A deck of `count` slides, firing `slidechanged` as Reveal does (synchronously). */
function fakeDeck(count: number) {
    const handlers = new Map<string, (() => void)[]>();
    const deck = {
        index: 0,
        fire(event: string) {
            for (const run of handlers.get(event) ?? []) run();
        },
        on(event: string, run: () => void) {
            handlers.set(event, [...(handlers.get(event) ?? []), run]);
        },
        next() {
            deck.index = Math.min(count - 1, deck.index + 1);
            deck.fire("slidechanged");
        },
        slide(h: number) {
            deck.index = h;
            deck.fire("slidechanged");
        },
        isLastSlide: () => deck.index === count - 1,
        availableFragments: () => ({prev: false, next: false}),
    };
    return deck satisfies RevealDeck;
}

/** Timers run by hand: `tick()` fires the one pending. */
function fakeTimers() {
    let pending: {run: () => void; ms: number; id: number} | null = null;
    let next = 1;
    const timers: Timers = {
        set: (run, ms) => {
            pending = {run, ms, id: next++};
            return pending.id;
        },
        clear: (id) => {
            if (pending?.id === id) pending = null;
        },
    };
    return {
        timers,
        get pending() {
            return pending;
        },
        tick() {
            const due = pending;
            pending = null;
            due?.run();
        },
    };
}

describe("slide-advance", () => {
    it("reads seconds, else null", () => {
        expect(slideAdvance(10)).toBe(10);
        expect(slideAdvance("15")).toBe(15);
        for (const off of [undefined, null, "off", 0, -1, 1.5, "fast", 3601]) expect(slideAdvance(off), String(off)).toBeNull();
    });

    it("comes from the page's frontmatter", () => {
        document.body.innerHTML = `<script type="application/json" data-mbr-globals>{"frontmatter": {"type": "report", "slide-advance": 7}, "extendedMeta": {"filePath": "r.md"}}</script>`;
        expect(pageInfo(document)?.slideAdvance).toBe(7);
        document.body.innerHTML = `<script type="application/json" data-mbr-globals>{"frontmatter": {"type": "report"}, "extendedMeta": {"filePath": "r.md"}}</script>`;
        expect(pageInfo(document)?.slideAdvance).toBeNull();
    });

    it("is a host message the widget accepts", () => {
        expect(hostMessage({lr: 1, type: "slides", action: "toggle"})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "slides", action: "rewind"})).toBeNull();
    });
});

describe("the slideshow", () => {
    it("advances on its interval and loops after the last slide", () => {
        const deck = fakeDeck(3);
        const clock = fakeTimers();
        const show = new Slideshow(deck, 5, clock.timers);
        expect(show.playing).toBe(false);
        expect(clock.pending).toBeNull();
        show.play();
        expect(clock.pending?.ms).toBe(5000);
        clock.tick();
        expect(deck.index).toBe(1);
        expect(show.playing).toBe(true);
        clock.tick();
        expect(deck.index).toBe(2);
        clock.tick();
        expect(deck.index).toBe(0);
        expect(show.playing).toBe(true);
    });

    it("pauses when the user moves the deck, and on toggle", () => {
        const deck = fakeDeck(3);
        const clock = fakeTimers();
        const show = new Slideshow(deck, null, clock.timers);
        expect(show.seconds).toBe(DEFAULT_SECONDS);
        show.toggle();
        expect(show.playing).toBe(true);
        deck.next(); // the user's arrow key
        expect(show.playing).toBe(false);
        expect(clock.pending).toBeNull();
        show.toggle();
        show.toggle();
        expect(show.playing).toBe(false);
        expect(clock.pending).toBeNull();
    });

    it("has a button that shows and flips the state", () => {
        const deck = fakeDeck(2);
        const clock = fakeTimers();
        const show = new Slideshow(deck, 8, clock.timers);
        const button = slideshowButton(document, show);
        expect(button.getAttribute("aria-pressed")).toBe("false");
        expect(button.textContent).toContain("8s");
        button.click();
        expect(show.playing).toBe(true);
        expect(button.getAttribute("aria-pressed")).toBe("true");
        expect(button.getAttribute("aria-label")).toContain("Pause");
        show.pause();
        expect(button.getAttribute("aria-pressed")).toBe("false");
    });
});
