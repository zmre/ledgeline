// The update checker's plain rules (plan 53): decoding the engine's status,
// when each dialog shows, when to ask again, the requests, and the
// "another modal is up" test.

import {describe, expect, it, vi} from "vitest";
import {
    cargoCommand,
    decodeUpdateStatus,
    isCheckPref,
    OTHER_MODAL_SELECTOR,
    otherModalOpen,
    shouldPoll,
    showAvailable,
    showConsent,
    UpdateRequestError,
    updateApi,
    type PromptContext,
    type UpdateStatus,
} from "./update.js";

const status = (over: Partial<UpdateStatus> = {}): UpdateStatus => ({
    current: "0.4.0",
    state: "idle",
    latest: null,
    url: null,
    skipped: false,
    cargo: false,
    error: null,
    ...over,
});
const AVAILABLE = status({state: "available", latest: "0.5.0", url: "https://github.com/zmre/ledgeline/releases/tag/v0.5.0"});

const ctx = (over: Partial<PromptContext> = {}): PromptContext => ({
    status: status(),
    pref: "ask",
    ledgerOpen: true,
    otherModal: false,
    dismissed: false,
    ...over,
});

describe("decodeUpdateStatus", () => {
    it("reads a full available answer", () => {
        expect(
            decodeUpdateStatus({
                current: "0.4.0",
                state: "available",
                latest: "0.5.0",
                url: "https://github.com/zmre/ledgeline/releases/tag/v0.5.0",
                skipped: false,
                cargo: true,
            })
        ).toEqual({...AVAILABLE, cargo: true});
    });

    it("fills the optional fields with null/false", () => {
        expect(decodeUpdateStatus({current: "0.4.0", state: "unavailable"})).toEqual(status({state: "unavailable"}));
    });

    it("rejects what isn't a status", () => {
        expect(decodeUpdateStatus(null)).toBeNull();
        expect(decodeUpdateStatus([])).toBeNull();
        expect(decodeUpdateStatus({current: "0.4.0"})).toBeNull();
        expect(decodeUpdateStatus({current: "0.4.0", state: "maybe"})).toBeNull();
    });

    it("never keeps a link that isn't https", () => {
        const decoded = decodeUpdateStatus({current: "0.4.0", state: "available", latest: "0.5.0", url: "javascript:alert(1)"});
        expect(decoded?.url).toBeNull();
        // ...and an "available" with nothing to open is not prompted about.
        expect(decoded?.state).toBe("failed");
    });

    it("keeps the error of a failed check", () => {
        expect(decodeUpdateStatus({current: "0.4.0", state: "failed", error: "offline"})?.error).toBe("offline");
    });
});

describe("isCheckPref", () => {
    it("accepts the three answers only", () => {
        expect(["ask", "on", "off"].every(isCheckPref)).toBe(true);
        expect(isCheckPref("yes")).toBe(false);
        expect(isCheckPref(true)).toBe(false);
    });
});

describe("showConsent", () => {
    it("asks when the engine can check, the pref is ask, a ledger is open and nothing else is up", () => {
        expect(showConsent(ctx())).toBe(true);
    });

    it.each<[string, Partial<PromptContext>]>([
        ["before the engine answers", {status: null}],
        ["when the engine can't check", {status: status({state: "unavailable"})}],
        ["once answered yes", {pref: "on"}],
        ["once answered no", {pref: "off"}],
        ["with no ledger open (or on the wizard)", {ledgerOpen: false}],
        ["over another modal", {otherModal: true}],
    ])("does not ask %s", (_, over) => {
        expect(showConsent(ctx(over))).toBe(false);
    });
});

describe("showAvailable", () => {
    const available = (over: Partial<PromptContext> = {}) => ctx({status: AVAILABLE, pref: "on", ...over});

    it("shows a newer release", () => {
        expect(showAvailable(available())).toBe(true);
    });

    it.each<[string, Partial<PromptContext>]>([
        ["before the engine answers", {status: null}],
        ["when up to date", {status: status({state: "upToDate", latest: "0.4.0"})}],
        ["while the check runs", {status: status({state: "pending"})}],
        ["when the check failed", {status: status({state: "failed", error: "offline"})}],
        ["for a skipped version", {status: {...AVAILABLE, skipped: true}}],
        ["once answered this launch", {dismissed: true}],
        ["over another modal", {otherModal: true}],
        ["with no ledger open", {ledgerOpen: false}],
    ])("does not show %s", (_, over) => {
        expect(showAvailable(available(over))).toBe(false);
    });
});

describe("shouldPoll", () => {
    it("asks again while the startup check is running", () => {
        expect(shouldPoll(status({state: "pending"}), "on", 0)).toBe(true);
        expect(shouldPoll(status({state: "pending"}), "ask", 0)).toBe(true);
    });

    it("asks again when on and not yet started, but not when it never will", () => {
        expect(shouldPoll(status({state: "idle"}), "on", 0)).toBe(true);
        expect(shouldPoll(status({state: "idle"}), "ask", 0)).toBe(false);
        expect(shouldPoll(status({state: "idle"}), "off", 0)).toBe(false);
    });

    it("stops after the last poll, and on any settled state", () => {
        expect(shouldPoll(status({state: "pending"}), "on", 2)).toBe(false);
        expect(shouldPoll(status({state: "pending"}), "on", 1, 1)).toBe(false);
        for (const state of ["unavailable", "upToDate", "available", "failed"] as const) {
            expect(shouldPoll(status({state}), "on", 0)).toBe(false);
        }
        expect(shouldPoll(null, "on", 0)).toBe(false);
    });
});

describe("cargoCommand", () => {
    it("names the crate", () => {
        expect(cargoCommand("ledgeline")).toBe("cargo install ledgeline --locked");
        expect(cargoCommand("ledgeline-invoicer")).toBe("cargo install ledgeline-invoicer --locked");
    });
});

describe("updateApi", () => {
    const json = (body: unknown, init: ResponseInit = {}) => new Response(JSON.stringify(body), {status: 200, ...init});

    it("GETs /api/update from the engine's address", async () => {
        const fetcher = vi.fn(() => Promise.resolve(json({current: "0.4.0", state: "idle"})));
        await expect(updateApi("http://127.0.0.1:5099", fetcher).status()).resolves.toEqual(status());
        const [url, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
        expect(url).toBe("http://127.0.0.1:5099/api/update");
        expect(init.method).toBe("GET");
        expect(init.body).toBeUndefined();
    });

    it("POSTs {manual} to /api/update/check", async () => {
        const fetcher = vi.fn(() => Promise.resolve(json(AVAILABLE)));
        await expect(updateApi("", fetcher).check(true)).resolves.toEqual(AVAILABLE);
        const [url, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
        expect(url).toBe("/api/update/check");
        expect(init.method).toBe("POST");
        expect(JSON.parse(init.body as string)).toEqual({manual: true});
    });

    it("throws the engine's reason and status on a refusal", async () => {
        const fetcher = vi.fn(() => Promise.resolve(json({error: "Checking for updates is off."}, {status: 409})));
        const failure = await updateApi("", fetcher)
            .check(false)
            .catch((e: unknown) => e);
        expect(failure).toBeInstanceOf(UpdateRequestError);
        expect((failure as UpdateRequestError).status).toBe(409);
        expect((failure as UpdateRequestError).message).toBe("Checking for updates is off.");
    });

    it("throws on a 404 without a JSON body (an engine without the route)", async () => {
        const fetcher = vi.fn(() => Promise.resolve(new Response("Not Found", {status: 404})));
        await expect(updateApi("", fetcher).status()).rejects.toThrow("HTTP 404");
    });

    it("throws when the network fails", async () => {
        const fetcher = vi.fn(() => Promise.reject(new TypeError("Failed to fetch")));
        await expect(updateApi("", fetcher).status()).rejects.toBeInstanceOf(UpdateRequestError);
    });

    it("throws on an answer that isn't a status", async () => {
        const fetcher = vi.fn(() => Promise.resolve(json({hello: "world"})));
        await expect(updateApi("", fetcher).status()).rejects.toThrow("wasn't an update status");
    });
});

describe("otherModalOpen", () => {
    // No DOM in this project: a root that answers the selector is enough.
    const root = (match: boolean) => ({querySelector: (selector: string) => (selector === OTHER_MODAL_SELECTOR && match ? {} : null)}) as unknown as ParentNode;

    it("asks the page for a modal that isn't an update dialog", () => {
        expect(otherModalOpen(root(true))).toBe(true);
        expect(otherModalOpen(root(false))).toBe(false);
        expect(OTHER_MODAL_SELECTOR).toContain(":not([data-update-dialog])");
    });

    it("is false with no page at all", () => {
        expect(otherModalOpen(undefined)).toBe(false);
    });
});
