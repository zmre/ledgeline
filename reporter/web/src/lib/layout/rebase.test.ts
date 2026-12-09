// The layout editor's save after the file changed on disk (decisions 2026-12-09).
import {describe, expect, it} from "vitest";
import type {LayoutSource} from "./api.js";
import {layoutUnchanged} from "./store.svelte.js";

const source = (over: Partial<LayoutSource> = {}): LayoutSource => ({
    path: "r.md",
    revision: "r1",
    template: '"a b"',
    gap: null,
    layout: null,
    undrawable: null,
    compact: null,
    sections: [{index: 0, title: "One", source: "heading", blocks: 1, area: "a", explicit: null}],
    ...over,
});

describe("layoutUnchanged", () => {
    it("ignores the revision (a snapshot write or prose elsewhere)", () => {
        expect(layoutUnchanged(source(), source({revision: "r2"}))).toBe(true);
    });

    it("is false when the template, the gap or the sections changed", () => {
        expect(layoutUnchanged(source(), source({template: '"a" "b"'}))).toBe(false);
        expect(layoutUnchanged(source(), source({gap: "1rem"}))).toBe(false);
        expect(layoutUnchanged(source(), source({sections: []}))).toBe(false);
    });
});
