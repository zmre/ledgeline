// The Reports PAGE and its remembered Commodities choices, mounted for real in
// jsdom against a stubbed `fetch` (`#lib/testing/fakeEngine`).
//
// Page-level because the property is the page's: it holds a link's choice for
// the tab the link opened on, and follows the remembered choices when they
// change under it. What it writes to the address bar is the observable.

import {render} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {replaceState} from "$app/navigation";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, routes, uiPrefsBody} from "#lib/testing/fakeEngine.js";
import Page from "./+page.svelte";

// The URL mirror writes through SvelteKit's router, which a bare mount has not
// started: the mock records what it would have written.
vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn()}));

/** The query string the page last wrote to the address bar. */
const written = (): URLSearchParams => {
    const url = vi.mocked(replaceState).mock.calls.at(-1)?.[0];
    return new URLSearchParams(String(url ?? "").split("?")[1] ?? "");
};

afterEach(() => {
    vi.unstubAllGlobals();
    vi.mocked(replaceState).mockClear();
    window.history.replaceState(null, "", "/");
});

describe("COMPONENT Reports page — a link's Commodities choice", () => {
    it("outlives a reconnect that reads the same remembered choices", async () => {
        await connectFakeEngine();
        window.history.replaceState(null, "", "/reports?tab=bs&in=EUR");
        render(Page);
        await vi.waitFor(() => expect(written().get("in")).toBe("EUR"));

        // A reconnect: the engine's view state read again, the same choices
        // under a new object.
        const before = settings.reportCommodities;
        vi.stubGlobal("fetch", routes({"/api/ui-prefs": uiPrefsBody({reportCommodities: before})}));
        await settings.loadUiPrefs(FAKE_ENGINE);
        expect(settings.reportCommodities).not.toBe(before);
        // Give the page's effects and the debounced mirror their turn.
        await new Promise((resolve) => setTimeout(resolve, 400));
        expect(written().get("tab")).toBe("bs");
        expect(written().get("in")).toBe("EUR");
    });
});
