// The stale-page reload's guard (plan 58 D1): once per text, also when
// sessionStorage is unavailable (code review 2026-12-08, finding 27).
import {describe, expect, it} from "vitest";
import type {RenderAll} from "../src/lib/types";
import {inMemory, shouldReload} from "./stale";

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
