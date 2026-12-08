// Reporter's assistant client (plan 57 phase 8): the shared routes, the
// shared error classes for the engine's plain-text refusals, and a 404 on
// the status route read as "this build has no assistant".
import {afterEach, describe, expect, it, vi} from "vitest";
import {ApiUnreachableError, ConflictError, NativeApiUnavailableError, NotFoundError, ValidationError} from "#ui/api/client.js";
import {aiRequest, reporterAssistantApi, usableErrorBody} from "./live";

interface Call {
    url: string;
    method: string;
    body: unknown;
    contentType: string | undefined;
}

function serve(status: number, body: string): Call[] {
    const calls: Call[] = [];
    vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string, init: RequestInit) => {
            const headers = init.headers as Record<string, string>;
            calls.push({
                url,
                method: init.method ?? "GET",
                body: typeof init.body === "string" ? JSON.parse(init.body) : init.body,
                contentType: headers["Content-Type"],
            });
            return new Response(body, {status});
        })
    );
    return calls;
}

const PROPOSAL = {
    id: "p1",
    title: "Log a stretch",
    rationale: "You said you stretched.",
    edits: ["routine:stretch done on 2026-12-07"],
    selection: [0],
    state: {state: "pending"},
    approvable: true,
    files: [{id: "tracking.journal", diff: "+x"}],
    checks: [],
    includeChanges: [],
    kind: "entries",
    report: null,
};

afterEach(() => vi.unstubAllGlobals());

describe("reporterAssistantApi", () => {
    it("reads a host file proposal from the shared route", async () => {
        const calls = serve(200, JSON.stringify(PROPOSAL));
        const proposal = await reporterAssistantApi().proposal("s 1", "p1");
        expect(calls[0].url).toBe("/api/ai/sessions/s%201/proposals/p1");
        expect(proposal.kind).toBe("entries");
        expect(proposal.report).toBeNull();
    });

    it("approves all, or a subset, as Ledgeline does", async () => {
        const calls = serve(200, JSON.stringify({applied: true, changeset: "c1", proposal: {...PROPOSAL, state: {state: "applied", changeset: "c1"}}}));
        const api = reporterAssistantApi();
        await api.approve("s1", "p1");
        await api.approve("s1", "p1", [0]);
        expect(calls.map((c) => [c.method, c.url, c.body])).toEqual([
            ["POST", "/api/ai/sessions/s1/proposals/p1/approve", {}],
            ["POST", "/api/ai/sessions/s1/proposals/p1/approve", {edits: [0]}],
        ]);
    });

    it("sends a message with its attachments only when there are some", async () => {
        const calls = serve(200, JSON.stringify({turn: 3}));
        const api = reporterAssistantApi();
        expect(await api.send("s1", "hi")).toBe(3);
        await api.send("s1", "hi", ["a1"]);
        expect(calls.map((c) => c.body)).toEqual([{text: "hi"}, {text: "hi", attachments: ["a1"]}]);
    });

    it("posts an attachment's bytes raw, its name in the query, and refuses one too big before sending", async () => {
        const calls = serve(200, JSON.stringify({id: "a1", name: "r.txt", kind: "text", text: "x", pages: null, truncated: false}));
        await reporterAssistantApi()
            .attach("s1", "r e.txt", new Uint8Array([1, 2]).buffer)
            .catch(() => {});
        expect(calls[0].url).toBe("/api/ai/sessions/s1/attachments?name=r%20e.txt");
        expect(calls[0].contentType).toBe("application/octet-stream");
        await expect(reporterAssistantApi().attach("s1", "big", new ArrayBuffer(21 * 1024 * 1024))).rejects.toBeInstanceOf(ValidationError);
        expect(calls.length).toBe(1);
    });

    it("reads a status 404 as a build without the assistant", async () => {
        serve(404, "");
        await expect(reporterAssistantApi().status()).rejects.toBeInstanceOf(NativeApiUnavailableError);
    });
});

describe("aiRequest", () => {
    it("maps the engine's plain-text refusals to the shared errors, sentence kept", async () => {
        for (const [status, kind] of [
            [400, ValidationError],
            [404, NotFoundError],
            [409, ConflictError],
            [503, ApiUnreachableError],
        ] as const) {
            serve(status, "the books changed since this was checked");
            const error = await aiRequest("", "POST", "/api/ai/x").catch((e: unknown) => e);
            expect(error).toBeInstanceOf(kind);
            expect((error as Error).message).toBe("the books changed since this was checked");
        }
    });

    it("never shows a page of HTML as the message", async () => {
        serve(500, "<html><body>proxy</body></html>");
        const error = await aiRequest("", "GET", "/api/ai/status").catch((e: unknown) => e);
        expect((error as Error).message).toContain("responded 500");
        expect(usableErrorBody("  sentence  ")).toBe("sentence");
        expect(usableErrorBody("x".repeat(3000))).toBe("");
    });

    it("reads a 200 that isn't JSON as not this engine", async () => {
        serve(200, "<!doctype html>");
        await expect(aiRequest("", "GET", "/api/ai/status")).rejects.toBeInstanceOf(NativeApiUnavailableError);
    });
});
