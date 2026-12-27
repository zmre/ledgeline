// The match proposals' list read: a failed one is asked for again rather than
// taken as this journal's answer.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {FAKE_ENGINE, matchesBody} from "#lib/testing/fakeEngine.js";
import {matches, resetMatches} from "./matches.svelte";

beforeEach(() => resetMatches());
afterEach(() => {
    resetMatches();
    vi.unstubAllGlobals();
});

describe("COMPONENT matches store: the list", () => {
    it("asks again after a failed read, on the next return to the window and not before", async () => {
        const answers = [new Response("busy", {status: 503}), Response.json(matchesBody({older: 4}))];
        const fetchMock = vi.fn(() => Promise.resolve(answers.shift() ?? Response.json(matchesBody())));
        vi.stubGlobal("fetch", fetchMock);
        await matches.sync(FAKE_ENGINE, "g1");
        expect(matches.error).not.toBeNull();
        expect(fetchMock).toHaveBeenCalledTimes(1);
        window.dispatchEvent(new Event("focus"));
        await vi.waitFor(() => expect(matches.older).toBe(4));
        expect(matches.error).toBeNull();
        window.dispatchEvent(new Event("focus"));
        await matches.sync(FAKE_ENGINE, "g1");
        expect(fetchMock).toHaveBeenCalledTimes(2);
    });
});
