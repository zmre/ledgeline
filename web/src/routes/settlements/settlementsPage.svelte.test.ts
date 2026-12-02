// The Invoices PAGE: it says what it does next to Ledgeline Invoicer in both
// states, with invoice matching on and before the ledger has a receivable or
// payable account (when a new user most needs to hear about the Invoicer).

import {render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {resetAccrual} from "#lib/accrual/store.svelte.js";
import {accrualStatusWire, serveAccrual} from "#lib/testing/accrualFixture.js";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => path}));

/** `serveAccrual`'s engine, plus `/api/invoicer` saying the desktop can open it. */
async function serve(enabled: boolean): Promise<void> {
    await serveAccrual(enabled ? {} : {status: accrualStatusWire({enabled: false})});
    const accrualFetch = globalThis.fetch;
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) =>
        new URL(String(input)).pathname.endsWith("/api/invoicer") ? Promise.resolve(Response.json({canOpen: true, link: null})) : accrualFetch(input, init)
    );
}

beforeEach(() => resetAccrual());
afterEach(() => {
    vi.unstubAllGlobals();
    resetAccrual();
});

describe("PAGE Invoices", () => {
    it.each([
        ["on", true, "settlements-panel"],
        ["off", false, "settlements-off"],
    ])("explains itself and offers the Invoicer with matching %s", async (_label, enabled, shown) => {
        await serve(enabled);
        const {default: Page} = await import("./+page.svelte");
        render(Page);
        expect(screen.getByTestId("invoicer-explanation").textContent?.replace(/\s+/g, " ")).toContain("Ledgeline Invoicer is a separate app");
        expect(await screen.findByTestId("invoicer-open")).toBeDefined();
        expect(await screen.findByTestId(shown)).toBeDefined();
    });
});
