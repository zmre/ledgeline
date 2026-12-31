// Going to a page by its keys, with the reports' filter on: the address it
// opens at has the filter from the start, so a reload right away keeps it.
// The page writes it there too, but only after a pause.

import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {goto} from "$app/navigation";
import {FILTERED_PAGES, reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {globalLayer} from "./navBindings";

vi.mock("$app/navigation", () => ({replaceState: vi.fn(), goto: vi.fn(), afterNavigate: vi.fn()}));
vi.mock("$app/state", () => ({page: {url: new URL("http://app.test/projections")}}));

const KEYS = {"/reports": "g r", "/holdings": "g h", "/budget": "g b"} as const;

const opened = (keys: string): string => {
    globalLayer()
        .bindings.find((binding) => binding.keys === keys)
        ?.run();
    return String(vi.mocked(goto).mock.calls.at(-1)?.[0]);
};

beforeEach(async () => {
    await connectFakeEngine({"/api/filter/preview": {transactions: 179, totalTransactions: 403, error: null}});
});

afterEach(async () => {
    await reportFilter.apply("");
    vi.unstubAllGlobals();
    vi.mocked(goto).mockClear();
});

describe("COMPONENT going to a page by its keys", () => {
    it.each(FILTERED_PAGES)("%s opens at an address with the filter in it", async (page) => {
        await reportFilter.apply("payee:'a|b'");
        const at = new URL(opened(KEYS[page]), "http://app.test");
        expect(at.pathname).toBe(page);
        expect(at.searchParams.get("q")).toBe("payee:'a|b'");
    });

    it.each(FILTERED_PAGES)("%s opens at its bare address without one", (page) => {
        expect(opened(KEYS[page])).toBe(page);
    });

    it("leaves it out of a page that doesn't have the field", async () => {
        await reportFilter.apply("payee:'a|b'");
        expect([opened("g j"), opened("g ,")]).toEqual(["/", "/settings"]);
    });
});
