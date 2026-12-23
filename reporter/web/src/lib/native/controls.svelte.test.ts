import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {CONTROLS_MS, Controls, controlsHintDue, isImmersive} from "./controls.svelte.js";

describe("UNIT a bare dashboard's controls", () => {
    beforeEach(() => void vi.useFakeTimers());
    afterEach(() => void vi.useRealTimers());

    it("fill the screen for dashboards and slides, not documents", () => {
        expect((["dashboard", "slides", "document", null] as const).map(isImmersive)).toEqual([true, true, false, false]);
    });

    it("show on a tap and hide again by themselves", () => {
        const controls = new Controls();
        controls.tap();
        vi.advanceTimersByTime(CONTROLS_MS - 1);
        expect(controls.shown).toBe(true);
        vi.advanceTimersByTime(1);
        expect(controls.shown).toBe(false);
    });

    it("hide on a second tap, and the first tap's timer doesn't cut a third short", () => {
        const controls = new Controls();
        controls.tap();
        controls.tap();
        expect(controls.shown).toBe(false);
        vi.advanceTimersByTime(CONTROLS_MS - 100);
        controls.tap();
        vi.advanceTimersByTime(200);
        expect(controls.shown).toBe(true);
    });

    it("are explained once, and never when that can't be remembered", () => {
        const saved = new Map<string, string>();
        const storage = {getItem: (k: string) => saved.get(k) ?? null, setItem: (k: string, v: string) => void saved.set(k, v)};
        expect([controlsHintDue(storage), controlsHintDue(storage)]).toEqual([true, false]);
        const broken = {
            getItem: () => null,
            setItem: () => {
                throw new Error("full");
            },
        };
        expect(controlsHintDue(broken)).toBe(false);
    });
});
