// A failed status load must not latch: coming back to the Holdings tab tries
// again, so the Update prices button can come back.

import {afterEach, describe, expect, it, vi} from "vitest";
import {pricesStore} from "./prices.svelte";

// The decoder is not what is under test: any JSON answer decodes.
vi.mock("#lib/api/nativeDecode.js", async (importOriginal) => ({
    ...(await importOriginal<typeof import("#lib/api/nativeDecode.js")>()),
    decodePricesStatus: (raw: unknown) => raw,
}));

const STATUS = {symbols: [], routes: [], files: []};

describe("pricesStore.ensureStatus", () => {
    afterEach(() => vi.unstubAllGlobals());

    it("retries a status load that failed, and not one that succeeded", async () => {
        const fetchMock = vi
            .fn()
            .mockResolvedValueOnce(new Response("Internal error: boom", {status: 500, statusText: "Internal Server Error"}))
            .mockResolvedValue(new Response(JSON.stringify(STATUS), {status: 200, headers: {"Content-Type": "application/json"}}));
        vi.stubGlobal("fetch", fetchMock);

        await pricesStore.ensureStatus("http://127.0.0.1:5000", 1);
        expect(pricesStore.status.status).toBe("error");
        expect(pricesStore.status.error?.message).toBe("Internal error: boom");

        await pricesStore.ensureStatus("http://127.0.0.1:5000", 1);
        expect(fetchMock).toHaveBeenCalledTimes(2);

        await pricesStore.ensureStatus("http://127.0.0.1:5000", 1);
        expect(fetchMock).toHaveBeenCalledTimes(2);
    });
});
