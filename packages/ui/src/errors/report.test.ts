// The client error hook and the reporter: the real message reaches the error
// page, the console keeps the error, and the engine's log gets one capped
// report per error.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {buildReport, configureErrorReporting, createHandleError, detailsText, errorDetails, reportClientError, resetReportingForTests} from "./report.js";

const fetchMock = vi.fn(() => Promise.resolve(new Response(null, {status: 204})));

beforeEach(() => {
    resetReportingForTests();
    vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    fetchMock.mockClear();
});

describe("errorDetails", () => {
    it("reads Errors, strings, message-bearing objects and anything else", () => {
        expect(errorDetails(new RangeError("Invalid time value")).message).toBe("Invalid time value");
        expect(errorDetails(new Error("")).message).toBe("Error");
        expect(errorDetails("plain").message).toBe("plain");
        expect(errorDetails({message: "shaped"}).message).toBe("shaped");
        expect(errorDetails(42).message).toBe("42");
        expect(errorDetails(undefined).message).toBe("undefined");
        expect(errorDetails("").message).toBe("Unknown error");
    });
});

describe("buildReport", () => {
    it("caps the message and stack so the body stays under the server's limit", () => {
        const error = new Error("m".repeat(5000));
        error.stack = "s".repeat(20_000);
        const report = buildReport("error", error, "/settings");
        expect(report.message.length).toBe(1000);
        expect(report.stack?.length).toBe(6000);
        expect(JSON.stringify(report).length).toBeLessThan(8 * 1024);
    });
});

describe("createHandleError", () => {
    it("keeps the real message for an app error, logs it and reports it", () => {
        const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
        const handle = createHandleError();
        const error = new TypeError("Cannot read properties of undefined (reading 'schedule')");
        const answer = handle({kind: "unknown", error, event: {url: new URL("http://127.0.0.1/settings?tab=sync")}});
        expect(answer).toEqual({message: "Cannot read properties of undefined (reading 'schedule')"});
        expect(consoleError).toHaveBeenCalledWith(error);
        expect(fetchMock).toHaveBeenCalledTimes(1);
        const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
        expect(url).toBe("/api/client-log");
        const body = JSON.parse(String(init.body)) as {source: string; route: string};
        expect(body.source).toBe("handleError");
        expect(body.route).toBe("/settings");
    });

    it("leaves a framework error (a 404) alone", () => {
        const handle = createHandleError();
        expect(handle({kind: "framework", error: {status: 404, message: "Not Found"}})).toBeUndefined();
        expect(fetchMock).not.toHaveBeenCalled();
    });
});

describe("reportClientError", () => {
    it("sends a repeated error once", () => {
        const report = buildReport("error", new Error("loop"), "/");
        reportClientError(report);
        reportClientError(report);
        expect(fetchMock).toHaveBeenCalledTimes(1);
    });

    it("goes to the configured engine, and nowhere when there is none", () => {
        configureErrorReporting(() => "http://127.0.0.1:5099/");
        reportClientError(buildReport("error", new Error("a"), "/"));
        expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe("http://127.0.0.1:5099/api/client-log");
        configureErrorReporting(() => null);
        reportClientError(buildReport("error", new Error("b"), "/"));
        expect(fetchMock).toHaveBeenCalledTimes(1);
    });

    it("never throws, even when fetch does", () => {
        vi.stubGlobal("fetch", () => {
            throw new Error("no network");
        });
        expect(() => reportClientError(buildReport("error", new Error("c"), "/"))).not.toThrow();
    });
});

describe("detailsText", () => {
    it("lists what a bug report needs", () => {
        const text = detailsText({app: "Ledgeline", status: 500, message: "boom", route: "/settings", stack: "at x"});
        expect(text).toContain("App: Ledgeline");
        expect(text).toContain("Status: 500");
        expect(text).toContain("Message: boom");
        expect(text).toContain("Page: /settings");
        expect(text).toContain("Stack:\nat x");
    });
});
