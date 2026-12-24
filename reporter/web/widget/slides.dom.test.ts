// Slides grow their charts into the room the slide has to spare (slides.ts),
// over a stand-in Reveal deck. jsdom does no layout, so sizes are stubbed.
import {afterEach, describe, expect, it} from "vitest";
import type {BlockView} from "./blocks";
import {slideHeights, slideSize} from "./slides";

/** A 700px-tall slide holding one block per kind, each drawn 240 tall and shown 240 tall. */
function deck(kinds: string[], used: number): BlockView[] {
    document.body.innerHTML = `<div class="reveal"><div class="slides"><section class="present"></section><section></section></div></div>`;
    const slides = document.querySelector<HTMLElement>(".slides")!;
    const section = document.querySelector<HTMLElement>("section.present")!;
    Object.defineProperty(slides, "offsetHeight", {value: 700});
    Object.defineProperty(section, "scrollHeight", {value: used});
    return kinds.map((kind, ordinal) => {
        const root = document.createElement("div");
        const body = document.createElement("div");
        body.className = "lr-content";
        body.innerHTML = `<svg data-kind="${kind}" height="240"></svg>`;
        body.querySelector("svg")!.getBoundingClientRect = () => ({height: 240}) as DOMRect;
        root.append(body);
        section.append(root);
        return {ordinal, id: null, root, body, generation: null};
    });
}

afterEach(() => (document.body.innerHTML = ""));

describe("slideSize", () => {
    it("is MBR's on a tablet or a desktop", () => {
        expect(slideSize(1194, 834)).toEqual({width: 960, height: 700});
    });

    it("is the screen's own on a phone, either way up", () => {
        expect(slideSize(402, 778)).toEqual({width: 402, height: 778});
        expect(slideSize(750, 381)).toEqual({width: 750, height: 381});
    });
});

describe("slideHeights", () => {
    it("grows a pie into the slide's spare height", () => {
        expect(slideHeights(document, deck(["pie"], 300), [])).toEqual([640]);
    });

    it("shares the room between the slide's charts, and leaves tables and tiles alone", () => {
        expect(slideHeights(document, deck(["bars", "tiles", "line"], 500), [])).toEqual([340, 0, 340]);
    });

    it("grows nothing on a full slide, or one already shrunk to fit", () => {
        expect(slideHeights(document, deck(["pie"], 696), [])).toBeNull();
        const views = deck(["pie"], 300);
        views[0]!.body.style.zoom = "0.8";
        expect(slideHeights(document, views, [])).toBeNull();
    });

    it("asks again only when a height moves by 8px or more", () => {
        expect(slideHeights(document, deck(["pie"], 300), [636])).toBeNull();
    });

    it("leaves charts on other slides alone", () => {
        const views = deck(["pie"], 300);
        document.querySelectorAll("section")[1]!.append(views[0]!.root);
        expect(slideHeights(document, views, [])).toBeNull();
    });
});
