import {afterEach, describe, expect, it, vi} from "vitest";
import {adoptInjectedToken, apiToken} from "#ui/api/client.js";

// Security finding 2 (defence in depth): the SPA takes the injected token off
// `window` at start, so a same-origin report frame can't read it from
// `window.parent` afterwards.
describe("adoptInjectedToken", () => {
    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it("keeps the token for requests and deletes the global", () => {
        const fake: {__LEDGELINE_TOKEN__?: string; location: {origin: string; hash: string}} = {
            __LEDGELINE_TOKEN__: "injected-token-0123",
            location: {origin: "http://127.0.0.1:5180", hash: ""},
        };
        vi.stubGlobal("window", fake);
        adoptInjectedToken();
        expect("__LEDGELINE_TOKEN__" in fake).toBe(false);
        expect(apiToken()).toBe("injected-token-0123");
    });
});
