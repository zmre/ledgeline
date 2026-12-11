// A panel that throws while rendering must not take the screen with it: the
// boundary shows the message with "Try again" in the panel's place, the tab
// strip beside it keeps working, and moving to another tab tries again.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {resetReportingForTests} from "./report.js";
import BoundaryHarness from "./testing/BoundaryHarness.svelte";

describe("ErrorBoundary", () => {
    const fetchMock = vi.fn(() => Promise.resolve(new Response(null, {status: 204})));
    beforeEach(() => {
        resetReportingForTests();
        vi.stubGlobal("fetch", fetchMock);
        vi.spyOn(console, "error").mockImplementation(() => {});
    });
    afterEach(() => {
        vi.unstubAllGlobals();
        vi.restoreAllMocks();
        fetchMock.mockClear();
    });

    it("shows the message in place of a throwing panel and keeps the tabs", async () => {
        const fail = $state({message: "unknown sync schedule 'hourly-ish'" as string | null});
        render(BoundaryHarness, {props: {fail, tab: "Sync"}});
        const alert = await screen.findByRole("alert");
        expect(alert.textContent).toContain("The Sync settings hit an error.");
        expect(alert.textContent).toContain("unknown sync schedule 'hourly-ish'");
        expect(screen.getByTestId("tabs")).toBeTruthy();
        expect(screen.queryByTestId("panel")).toBeNull();
        expect(screen.getByRole("button", {name: "Copy details"})).toBeTruthy();
    });

    it("reports the error to the engine's log", async () => {
        const fail = $state({message: "kaboom" as string | null});
        render(BoundaryHarness, {props: {fail, tab: "Prices"}});
        await screen.findByRole("alert");
        expect(fetchMock).toHaveBeenCalledTimes(1);
        const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
        expect(url).toBe("/api/client-log");
        const body = JSON.parse(String(init.body)) as {source: string; message: string};
        expect(body.source).toBe("boundary");
        expect(body.message).toBe("kaboom");
    });

    it("Try again renders the panel once it no longer throws", async () => {
        const fail = $state({message: "kaboom" as string | null});
        render(BoundaryHarness, {props: {fail, tab: "Prices"}});
        await screen.findByRole("alert");
        fail.message = null;
        await fireEvent.click(screen.getByRole("button", {name: "Try again"}));
        expect((await screen.findByTestId("panel")).textContent).toBe("panel content");
        expect(screen.queryByRole("alert")).toBeNull();
    });

    it("a new tab clears the failure", async () => {
        const fail = $state({message: "kaboom" as string | null});
        const {rerender} = render(BoundaryHarness, {props: {fail, tab: "Prices"}});
        await screen.findByRole("alert");
        fail.message = null;
        await rerender({fail, tab: "General"});
        expect((await screen.findByTestId("panel")).textContent).toBe("panel content");
    });
});
