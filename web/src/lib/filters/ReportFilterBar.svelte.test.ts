// The bar above every report: that it says what is filtered, and that one
// press or one key undoes it.

import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {reportFilter} from "#lib/stores/reportFilter.svelte.js";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import ReportFilterBar from "./ReportFilterBar.svelte";

const status = (): string => screen.getByTestId("report-filter-status").textContent.replace(/\s+/g, " ").trim();
const field = (): HTMLInputElement => screen.getByRole("combobox", {name: "Filter reports"});
const press = (key: string): void => keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));

const connect = (preview: Record<string, unknown>, offers: unknown[] = []): Promise<unknown> =>
    connectFakeEngine({
        "/api/filter/preview": {transactions: 179, totalTransactions: 1403, error: null, ...preview},
        "/api/filter/instead": {offers},
        "/api/filter/suggest": {suggestions: []},
    });

beforeEach(() => connect({}));
afterEach(async () => {
    await reportFilter.apply("");
    vi.unstubAllGlobals();
});

describe("COMPONENT ReportFilterBar", () => {
    it("is one empty field and no words while nothing is filtered", () => {
        render(ReportFilterBar);
        expect(field().value).toBe("");
        expect(status()).toBe("");
        // On a phone it folds away altogether.
        expect(screen.getByTestId("report-filter").className).toContain("hidden sm:block");
    });

    it("says what is filtered and how much is left, and never folds then", async () => {
        render(ReportFilterBar);
        await fireEvent.input(field(), {target: {value: ":js"}});
        await fireEvent.keyDown(field(), {key: "Enter"});
        await waitFor(() => expect(status()).toContain("Filtered by :js 179 of 1,403 transactions"));
        const bar = screen.getByTestId("report-filter").className;
        expect(bar).toContain("sticky");
        expect(bar).not.toContain("hidden");
    });

    it.each([
        ["Clear", () => fireEvent.click(screen.getByRole("button", {name: "Clear"}))],
        ["the ✕", () => fireEvent.click(screen.getByRole("button", {name: "Clear filter"}))],
        ["the \\ key", () => press("\\")],
    ])("is undone by %s", async (_, undo) => {
        await reportFilter.apply(":js");
        render(ReportFilterBar);
        await undo();
        await waitFor(() => expect(status()).toBe(""));
        expect({field: field().value, applied: reportFilter.applied}).toEqual({field: "", applied: ""});
    });

    it("opens with `/`, folded or not, its text selected", async () => {
        const view = render(ReportFilterBar);
        press("/");
        expect(document.activeElement).toBe(field());
        expect(screen.getByTestId("report-filter").className).not.toContain("hidden");
        view.unmount();
        await reportFilter.apply(":js");
        render(ReportFilterBar);
        press("/");
        expect([field().selectionStart, field().selectionEnd]).toEqual([0, 3]);
    });

    it("folds again when left empty", async () => {
        render(ReportFilterBar);
        press("/");
        await fireEvent.blur(field());
        expect(screen.getByTestId("report-filter").className).toContain("hidden");
    });

    it("folds again when a filter opened with `/` is cleared", async () => {
        render(ReportFilterBar);
        press("/");
        await fireEvent.input(field(), {target: {value: ":js"}});
        await fireEvent.keyDown(field(), {key: "Enter"});
        await waitFor(() => expect(status()).toContain("Filtered by"));
        press("\\");
        await waitFor(() => expect(status()).toBe(""));
        expect(screen.getByTestId("report-filter").className).toContain("hidden");
    });

    it("offers what to use when nothing matches", async () => {
        await connect({transactions: 0}, [{reason: null, label: "Show the payee Corner Market instead", text: "payee:corner", transactions: 87}]);
        render(ReportFilterBar);
        await reportFilter.apply("corner");
        await waitFor(() => expect(status()).toContain("Nothing in these books matches corner"));
        await fireEvent.click(await screen.findByRole("button", {name: "Show the payee Corner Market instead"}));
        await waitFor(() => expect(field().value).toBe("payee:corner"));
    });

    it("asks for what Holdings would make of the words, on Holdings", async () => {
        await connect({transactions: 0});
        const asked: string[] = [];
        const answer = globalThis.fetch as unknown as (url: string) => Promise<Response>;
        vi.stubGlobal("fetch", (url: string) => {
            asked.push(String(url));
            return answer(String(url));
        });
        render(ReportFilterBar, {place: "holdings"});
        expect(field().placeholder).toContain("stock");
        await fireEvent.input(field(), {target: {value: "aapl"}});
        await waitFor(() => expect(asked.some((url) => url.includes("/api/filter/suggest?in=holdings"))).toBe(true));
        await fireEvent.keyDown(field(), {key: "Enter"});
        await waitFor(() => expect(asked.some((url) => url.includes("/api/filter/instead?in=holdings"))).toBe(true));
    });

    it("says which stocks a plain word found on Holdings", async () => {
        const found = {stocks: ["Nordlys Shipping · NORD"], accounts: false, spelledOut: "cur:NORD"};
        await connect({transactions: 2, found});
        render(ReportFilterBar, {place: "holdings"});
        await fireEvent.input(field(), {target: {value: "nord"}});
        await fireEvent.keyDown(field(), {key: "Enter"});
        await waitFor(() => expect(status()).toContain("Filtered by nord Found by stock: Nordlys Shipping · NORD 2 of 1,403 transactions"));
        expect(field().value).toBe("nord");
    });

    it("says why a filter can't be read, and what is still shown", async () => {
        render(ReportFilterBar);
        await connect({transactions: null, error: "`date:` can't be used in this filter."});
        await reportFilter.apply("date:2026");
        await waitFor(() => expect(status()).toBe("date: can't be used in this filter. Still showing everything."));
        expect(field().getAttribute("aria-invalid")).toBe("true");
        expect(field().getAttribute("aria-describedby")).toBe(screen.getByTestId("report-filter-status").id);
    });
});
