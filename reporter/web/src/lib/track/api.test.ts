// Track's client: what goes over the wire (decisions 2026-12-09, item 3).
import {afterEach, describe, expect, it, vi} from "vitest";
import {markTemplate} from "./api.js";

afterEach(() => vi.unstubAllGlobals());

describe("markTemplate", () => {
    it("sends the entry's note, so the server checks the description too", async () => {
        const fetch = vi.fn(() => Promise.resolve(new Response(JSON.stringify({file: "main.journal", name: "coffee"}), {status: 200})));
        vi.stubGlobal("fetch", fetch);
        await markTemplate({journal: "main.journal", file: "main.journal", line: 12, date: "2026-12-01", note: "Corner cafe", name: "coffee"});
        const [path, init] = fetch.mock.calls[0] as unknown as [string, RequestInit];
        expect(path).toBe("/api/track/template");
        expect(JSON.parse(init.body as string)).toEqual({
            journal: "main.journal",
            file: "main.journal",
            line: 12,
            date: "2026-12-01",
            note: "Corner cafe",
            name: "coffee",
        });
    });
});
