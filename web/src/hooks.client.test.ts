// The client error hook: an exception in a page's code reaches the error page
// with its real message, not SvelteKit's "Internal Error".

import {afterEach, describe, expect, it, vi} from "vitest";
import {handleError} from "./hooks.client";

describe("UNIT hooks.client handleError", () => {
    afterEach(() => {
        vi.unstubAllGlobals();
        vi.restoreAllMocks();
    });

    it("returns the thrown error's message and keeps it in the console", async () => {
        vi.stubGlobal(
            "fetch",
            vi.fn(() => Promise.resolve(new Response(null, {status: 204})))
        );
        const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
        const error = new RangeError("Invalid time value");
        const answer = await handleError({kind: "unknown", error, event: {url: new URL("http://127.0.0.1/settings?tab=sync")}} as Parameters<
            typeof handleError
        >[0]);
        expect(answer).toEqual({message: "Invalid time value"});
        expect(consoleError).toHaveBeenCalledWith(error);
    });
});
