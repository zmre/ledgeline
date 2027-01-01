// How long a request may take before the app says the server didn't answer.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {ApiTimeoutError} from "#ui/api/client.js";
import {exportPdf, exportWorkbook, fetchCapabilities, fetchReport, openFolder, requestLimit} from "./api.js";
import {httpSyncApi} from "./sync/api.js";
import {fetchTrackers, logEntry, type LogInput} from "./track/api.js";

const MINUTE = 60_000;

beforeEach(() => {
    vi.useFakeTimers();
    // A server that takes the request and never answers.
    vi.stubGlobal(
        "fetch",
        vi.fn((_: string, init: RequestInit) => new Promise((_resolve, reject) => init.signal?.addEventListener("abort", () => reject(new Error("aborted")))))
    );
});
afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
});

async function failsAfter(run: () => Promise<unknown>, ms: number): Promise<void> {
    const failed = vi.fn();
    void run().catch(failed);
    await vi.advanceTimersByTimeAsync(ms - 1000);
    expect(failed).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2000);
    expect(failed.mock.calls[0]?.[0]).toBeInstanceOf(ApiTimeoutError);
}

describe("request limits", () => {
    it("give up in 30 s on what needs no books", () => failsAfter(fetchCapabilities, 30_000));
    it("wait ten minutes for a report", () => failsAfter(() => fetchReport("a.md"), 10 * MINUTE));
    it("wait ten minutes for a track write", () => failsAfter(() => logEntry({} as LogInput), 10 * MINUTE));

    it.each([
        ["a sync", () => httpSyncApi.now()],
        ["a save dialog", () => exportPdf("a.md")],
        ["a workbook of every block", () => exportWorkbook("a.md")],
        ["every tracker", () => fetchTrackers("2026-12-08")],
    ])("never cut off %s", async (_, run) => {
        const failed = vi.fn();
        void run().catch(failed);
        await vi.advanceTimersByTimeAsync(120 * MINUTE);
        expect(failed).not.toHaveBeenCalled();
    });

    it("cover a body that stalls after the headers", async () => {
        vi.stubGlobal(
            "fetch",
            vi.fn((_: string, init: RequestInit) =>
                Promise.resolve({
                    ok: true,
                    status: 200,
                    json: () => new Promise((_resolve, reject) => init.signal?.addEventListener("abort", () => reject(new Error("aborted")))),
                })
            )
        );
        await failsAfter(fetchCapabilities, 30_000);
    });

    it("ignore a query", () => {
        expect(requestLimit("/api/track?today=2026-12-08")).toBeNull();
        expect(requestLimit("/api/version?x=1")).toBe(30_000);
    });
});

describe("opening a folder", () => {
    it("says when the unlock page has something to ask first", async () => {
        vi.stubGlobal(
            "fetch",
            vi.fn(() => Promise.resolve({ok: true, status: 200, json: () => Promise.resolve({unlock: true})}))
        );
        expect(await openFolder("/Users/robin/Books.dmg")).toBe("unlock");
    });
});
