// The Invoices page's word on Ledgeline Invoicer, against a fake engine: the
// explanation always, the button only where `/api/invoicer` says the host can
// open it (the mirror of the invoicer's "Open in Ledgeline only where the
// server can"), the iOS link followed rather than posted, and the host's
// sentence when it can't.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {decodeInvoicerStatus} from "../invoicer";
import InvoicerNote from "./InvoicerNote.svelte";

const LINK = "ledgeline-invoicer-app://open?books=0F8B6C1E-7A2D-4C55-9E1B-3D2A1C0B9E8F";

interface Seen {
    method: string;
    path: string;
}

/** A fake engine answering `/api/invoicer` with `status`, and the open POST with `opened`. */
async function serve(status: unknown, opened: Response = Response.json({done: true})): Promise<Seen[]> {
    await connectFakeEngine();
    const seen: Seen[] = [];
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(String(input));
        const method = init?.method ?? "GET";
        seen.push({method, path: url.pathname});
        if (method === "GET" && url.pathname.endsWith("/api/invoicer")) {
            return Promise.resolve(status instanceof Response ? status : Response.json(status));
        }
        if (method === "POST" && url.pathname.endsWith("/api/invoicer/open")) return Promise.resolve(opened);
        return Promise.resolve(new Response(`no route for ${url}`, {status: 404}));
    });
    return seen;
}

/** Mount, and wait for the status read to land. */
async function mount(seen: Seen[]): Promise<void> {
    render(InvoicerNote);
    await vi.waitFor(() => expect(seen.some((r) => r.path.endsWith("/api/invoicer"))).toBe(true));
    // One more turn for the answer to be decoded and rendered.
    await new Promise((resolve) => setTimeout(resolve, 0));
}

afterEach(() => {
    vi.unstubAllGlobals();
});

describe("COMPONENT InvoicerNote", () => {
    it("explains the page and the Invoicer, with no button where the host can't open it", async () => {
        await mount(await serve({canOpen: false, link: null}));
        const text = (screen.getByTestId("invoicer-explanation").textContent ?? "").replace(/\s+/g, " ");
        expect(text).toContain("matches the invoices and bills already in your journal");
        expect(text).toContain("Ledgeline Invoicer is a separate app");
        expect(text).not.toContain("—");
        expect(screen.queryByTestId("invoicer-open")).toBeNull();
        expect(screen.getByTestId("invoicer-docs").getAttribute("href")).toBe("https://zmre.github.io/ledgeline/invoicer/");
    });

    it("shows no button against an engine that predates the route", async () => {
        await mount(await serve(new Response("no route", {status: 404})));
        expect(screen.getByTestId("invoicer-explanation")).toBeDefined();
        expect(screen.queryByTestId("invoicer-open")).toBeNull();
    });

    it("opens the Invoicer through the desktop host", async () => {
        const seen = await serve({canOpen: true, link: null});
        await mount(seen);
        const button = await screen.findByTestId("invoicer-open");
        expect(button.tagName).toBe("BUTTON");
        expect(button.textContent?.trim()).toBe("Open Ledgeline Invoicer");
        await fireEvent.click(button);
        await vi.waitFor(() => expect(seen.filter((r) => r.method === "POST").map((r) => r.path)).toEqual(["/api/invoicer/open"]));
        expect(screen.queryByTestId("invoicer-failed")).toBeNull();
    });

    it("says why when the Invoicer isn't installed", async () => {
        const seen = await serve({canOpen: true, link: null}, new Response("Ledgeline Invoicer isn't installed on this Mac", {status: 500}));
        await mount(seen);
        await fireEvent.click(await screen.findByTestId("invoicer-open"));
        const failed = await screen.findByTestId("invoicer-failed");
        expect(failed.textContent).toBe("Ledgeline Invoicer isn't installed on this Mac");
    });

    it("follows the iOS link instead of posting", async () => {
        const seen = await serve({canOpen: true, link: LINK});
        await mount(seen);
        const link = await screen.findByTestId("invoicer-open");
        expect(link.tagName).toBe("A");
        expect(link.getAttribute("href")).toBe(LINK);
        expect(seen.some((r) => r.method === "POST")).toBe(false);
    });
});

describe("decodeInvoicerStatus", () => {
    it("takes the two shapes the engine sends", () => {
        expect(decodeInvoicerStatus({canOpen: false, link: null})).toEqual({canOpen: false, link: null});
        expect(decodeInvoicerStatus({canOpen: true, link: LINK})).toEqual({canOpen: true, link: LINK});
    });

    it("refuses a link to anything but the Invoicer", () => {
        expect(() => decodeInvoicerStatus({canOpen: true, link: "javascript:alert(1)"})).toThrow();
        expect(() => decodeInvoicerStatus({canOpen: "yes", link: null})).toThrow();
        expect(() => decodeInvoicerStatus(null)).toThrow();
    });
});
