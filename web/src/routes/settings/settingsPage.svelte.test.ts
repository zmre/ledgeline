// The Settings PAGE against its address: a generated posting's link
// (`?tab=auto&rule=N`) outlines that rule, and only while the address names it.

import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {AUTO_RULES_LISTING} from "#lib/testing/autoRow.js";
import {connectFakeEngine, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";

/** What the page asked to run after every navigation. */
let navigated: () => void = () => undefined;
vi.mock("$app/navigation", () => ({
    afterNavigate: (callback: () => void) => (navigated = callback),
    goto: vi.fn(),
    replaceState: (url: string) => history.replaceState(null, "", url),
}));
vi.mock("$app/paths", () => ({resolve: (path: string) => path}));

/** Land on `/settings?SEARCH`, as following a link there does. */
async function follow(search: string): Promise<void> {
    history.replaceState(null, "", `/settings?${search}`);
    navigated();
    await tick();
}

const outlined = (): (string | null)[] => screen.getAllByTestId("settings-auto-rule").map((row) => row.getAttribute("aria-current"));

beforeEach(async () => {
    history.replaceState(null, "", "/settings?tab=auto&rule=2");
    await connectFakeEngine({"/api/auto-rules": AUTO_RULES_LISTING, "/api/journal": FAKE_JOURNAL_INFO});
    const {default: Page} = await import("./+page.svelte");
    render(Page);
    await waitFor(() => expect(outlined()).toEqual([null, null, "true"]));
});
afterEach(() => {
    vi.unstubAllGlobals();
    history.replaceState(null, "", "/");
});

describe("PAGE Settings — the rule an address names", () => {
    it("drops the outline once a link goes to the tab without naming a rule", async () => {
        await follow("tab=auto");
        expect(outlined()).toEqual([null, null, null]);
        await follow("tab=auto&rule=0");
        expect(outlined()).toEqual(["true", null, null]);
    });

    it("does not outline the rule again on coming back to the tab", async () => {
        await follow("tab=hledgerConf");
        await fireEvent.click(screen.getByRole("tab", {name: "Automatic postings"}));
        await waitFor(() => expect(screen.getAllByTestId("settings-auto-rule")).toHaveLength(3));
        expect(outlined()).toEqual([null, null, null]);
    });

    it("nor after leaving by the tab strip, which puts no rule back in the address", async () => {
        await fireEvent.click(screen.getByRole("tab", {name: "Account Aliases"}));
        await fireEvent.click(screen.getByRole("tab", {name: "Automatic postings"}));
        await waitFor(() => expect(outlined()).toEqual([null, null, null]));
        await waitFor(() => expect(window.location.search).toBe("?tab=auto"));
    });
});
