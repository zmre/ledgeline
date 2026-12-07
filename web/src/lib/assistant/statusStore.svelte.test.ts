// The assistant's status (plan 49 A1) through the real client and decoders
// over a stubbed `fetch`: an engine without the route is "not built", never an
// error, and a failed refresh keeps the last answer.

import {afterEach, describe, expect, it, vi} from "vitest";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {liveAssistantApi} from "./live";
import {OFF_STATUS, statusBody} from "#ui/assistant/fixtures.js";
import {AssistantStatus} from "#ui/assistant/statusStore.svelte.js";

const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), {status, headers: {"Content-Type": "application/json"}});

function engine(answer: () => Response): string[] {
    const urls: string[] = [];
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        urls.push(String(input));
        return Promise.resolve(answer());
    });
    return urls;
}

afterEach(() => {
    vi.unstubAllGlobals();
});

describe("UNIT AssistantStatus", () => {
    it("is enabled only when the engine says so", async () => {
        const urls = engine(() => json(statusBody()));
        const store = new AssistantStatus();
        expect(store.enabled).toBe(false);
        await store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        expect(urls).toEqual([`${FAKE_ENGINE}/api/ai/status`]);
        expect(store.enabled).toBe(true);
        expect(store.profile?.id).toBe("local");
    });

    it("is off with nothing configured", async () => {
        engine(() => json(OFF_STATUS));
        const store = new AssistantStatus();
        await store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        expect(store.enabled).toBe(false);
        expect(store.built).toBe(true);
        expect(store.profile).toBeNull();
    });

    it("reads a 404 as a build without the assistant", async () => {
        engine(() => new Response("not found", {status: 404}));
        const store = new AssistantStatus();
        await store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        expect(store.built).toBe(false);
        expect(store.enabled).toBe(false);
        expect(store.error).toBeNull();
    });

    it("keeps the last answer when a refresh fails", async () => {
        let down = false;
        engine(() => (down ? new Response("boom", {status: 500}) : json(statusBody())));
        const store = new AssistantStatus();
        await store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        down = true;
        await store.refresh();
        expect(store.enabled).toBe(true);
        expect(store.error).toBe("boom");
    });

    it("drops an answer from a previous connection", async () => {
        let resolve: (r: Response) => void = () => {};
        vi.stubGlobal("fetch", () => new Promise<Response>((r) => (resolve = r)));
        const store = new AssistantStatus();
        const first = store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        const late = resolve;
        vi.stubGlobal("fetch", () => Promise.resolve(json(OFF_STATUS)));
        await store.connect(FAKE_ENGINE, liveAssistantApi(FAKE_ENGINE));
        late(json(statusBody()));
        await first;
        expect(store.enabled).toBe(false);
    });
});
