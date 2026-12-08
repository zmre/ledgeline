import {flushSync} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {handlerFor, provideActions, resetActions, runAction} from "./registry.svelte";

afterEach(() => resetActions());

describe("action registry", () => {
    it("runs a provided handler while its owner lives, and forgets it after", () => {
        const run = vi.fn();
        const cleanup = $effect.root(() => {
            provideActions({help: {run}});
        });
        flushSync();
        expect(handlerFor("help")).toBeDefined();
        runAction("help");
        expect(run).toHaveBeenCalledOnce();
        cleanup();
        flushSync();
        expect(handlerFor("help")).toBeUndefined();
    });

    it("skips a disabled handler", () => {
        const run = vi.fn();
        const cleanup = $effect.root(() => {
            provideActions({help: {run, enabled: () => false}});
        });
        flushSync();
        runAction("help");
        expect(run).not.toHaveBeenCalled();
        cleanup();
    });
});
