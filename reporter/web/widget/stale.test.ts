// The stale-page reload's guard (plan 58 D1): once per text, also when
// sessionStorage is unavailable (code review 2026-12-08, finding 27).
import {describe, expect, it} from "vitest";
import type {RenderAll} from "../src/lib/types";
import {inMemory, shouldReload, windowNameMemory, WINDOW_NAME_PREFIX} from "./stale";

const body = (...ids: string[]): RenderAll => ({blocks: ids.map((id, ordinal) => ({id, ordinal}))}) as unknown as RenderAll;

describe("stale page reload", () => {
    it("reloads once per text with storage", () => {
        const memory = inMemory();
        expect(shouldReload(memory, "r.md", 1, body("a", "b"))).toBe(true);
        expect(shouldReload(memory, "r.md", 1, body("a", "b"))).toBe(false);
        // A newer text reloads again; a matching page forgets.
        expect(shouldReload(memory, "r.md", 1, body("a", "b", "c"))).toBe(true);
        expect(shouldReload(memory, "r.md", 3, body("a", "b", "c"))).toBe(false);
        expect(shouldReload(memory, "r.md", 1, body("a", "b", "c"))).toBe(true);
    });

    it("reloads at most once per mismatch without storage", () => {
        expect(shouldReload(null, "nostore.md", 1, body("a", "b"))).toBe(true);
        expect(shouldReload(null, "nostore.md", 1, body("a", "b"))).toBe(false);
        expect(shouldReload(null, "nostore.md", 2, body("a", "b"))).toBe(false);
        expect(shouldReload(null, "nostore.md", 1, body("a", "b"))).toBe(true);
    });
});

describe("window.name memory (sessionStorage blocked)", () => {
    it("survives a reload: one reload per mismatch", () => {
        const win = {name: ""};
        // The page before the reload.
        expect(shouldReload(windowNameMemory(win), "r.md", 1, body("a", "b"))).toBe(true);
        // A fresh page (a new memory over the same window.name): no second reload.
        expect(shouldReload(windowNameMemory(win), "r.md", 1, body("a", "b"))).toBe(false);
        expect(shouldReload(windowNameMemory(win), "r.md", 1, body("a", "b", "c"))).toBe(true);
        // A matching page forgets, and gives the name back as it was.
        expect(shouldReload(windowNameMemory(win), "r.md", 3, body("a", "b", "c"))).toBe(false);
        expect(win.name).toBe("");
    });

    it("keeps a name the page already had", () => {
        const win = {name: "someone else's"};
        const memory = windowNameMemory(win);
        memory.setItem("lr-reloaded:r.md", "a,b");
        expect(win.name.startsWith("someone else's\n" + WINDOW_NAME_PREFIX)).toBe(true);
        expect(windowNameMemory(win).getItem("lr-reloaded:r.md")).toBe("a,b");
        memory.setItem("lr-reloaded:other.md", "x");
        memory.removeItem("lr-reloaded:r.md");
        expect(memory.getItem("lr-reloaded:other.md")).toBe("x");
        memory.removeItem("lr-reloaded:other.md");
        expect(win.name).toBe("someone else's");
    });

    it("ignores a name that only looks like ours", () => {
        for (const name of ["xlr-stale:{}", "lr-stale:not json", 'lr-stale:["a"]', "a\nlr-stale:{"]) {
            const win = {name};
            const memory = windowNameMemory(win);
            expect(memory.getItem("k")).toBeNull();
            memory.setItem("k", "v");
            expect(windowNameMemory(win).getItem("k")).toBe("v");
            memory.removeItem("k");
            expect(win.name).toBe(name);
        }
    });
});
