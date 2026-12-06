// The column menu opens.
//
// That sentence is the whole point of this file. The menu was a daisyUI
// dropdown whose open state lived entirely in CSS — `.dropdown-content` is
// `display:none` until the wrapper matches `:focus-within` — so opening it
// depended on a `<button>` taking focus when clicked, which on macOS WebKit it
// does not. The control was unopenable by mouse in the WKWebView this app ships
// in, and no test could see it: jsdom has no CSS engine, so `:focus-within`
// resolves to nothing here and a CSS-only dropdown is untestable BY
// CONSTRUCTION.
//
// `<details>` moves that state into the DOM, where it can be asserted. Keeping
// these assertions honest therefore means keeping the mechanism honest — if
// someone converts this back to a focus-driven dropdown, the first test fails.

import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it} from "vitest";
import {settings} from "#lib/stores/settings.svelte.js";
import ColumnMenu from "./ColumnMenu.svelte";

/**
 * Let the DOM and Svelte both catch up.
 *
 * `<details>` fires `toggle` as a TASK, not a microtask, so `bind:open` has not
 * seen the click yet when `tick()` alone resolves — and the Escape listener is
 * attached by an `$effect` that depends on the value `bind:open` is about to
 * write. One macrotask, then one flush.
 */
async function settle(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 0));
    await tick();
}

let columnsBefore: typeof settings.columns;
let prefsBefore: {rows: typeof settings.journalRows; detail: boolean; amounts: typeof settings.journalAmounts};

beforeEach(() => {
    columnsBefore = settings.columns;
    prefsBefore = {rows: settings.journalRows, detail: settings.journalDetail, amounts: settings.journalAmounts};
    // The column tests below are about compact rows, where every column switches.
    settings.journalRows = "compact";
    settings.journalDetail = false;
    settings.journalAmounts = "signed";
});

afterEach(() => {
    settings.columns = columnsBefore;
    settings.journalRows = prefsBefore.rows;
    settings.journalDetail = prefsBefore.detail;
    settings.journalAmounts = prefsBefore.amounts;
});

describe("COMPONENT ColumnMenu", () => {
    it("REGRESSION: opens on a click, with no dependence on the trigger taking focus", () => {
        const {container} = render(ColumnMenu);
        const details = container.querySelector("details");
        const summary = container.querySelector("summary");

        expect(details?.open).toBe(false);
        summary?.click();
        expect(details?.open).toBe(true);
    });

    it("keeps its open state in the DOM rather than in a CSS pseudo-class", () => {
        // The mechanism, pinned. A `<div class="dropdown">` holding a `<button>`
        // renders identically here and is broken in the browser, so asserting
        // the visible result is not enough — the CAUSE has to be asserted.
        const {container} = render(ColumnMenu);

        expect(container.querySelector("details.dropdown")).not.toBeNull();
        expect(container.querySelector("details > summary")).not.toBeNull();
        // The old markup, which must not come back.
        expect(container.querySelector("div.dropdown > button")).toBeNull();
    });

    it("closes again on a second click and on Escape", async () => {
        const {container} = render(ColumnMenu);
        const details = container.querySelector("details");
        const summary = container.querySelector("summary");

        summary?.click();
        await settle();
        expect(details?.open).toBe(true);

        summary?.click();
        await settle();
        expect(details?.open).toBe(false);

        summary?.click();
        await settle();
        document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape"}));
        await settle();
        expect(details?.open).toBe(false);
    });

    it("still toggles the columns it is there to toggle", () => {
        render(ColumnMenu);
        const before = settings.columns.status;

        screen.getByRole("checkbox", {name: "Status"}).click();

        expect(settings.columns.status).toBe(!before);
    });

    it("offers every column", () => {
        render(ColumnMenu);

        for (const label of ["Date", "Status", "Description", "Accounts", "Amount"]) {
            expect(screen.getByRole("checkbox", {name: label})).toBeDefined();
        }
    });

    it("is the View menu (plan 52 D17)", () => {
        render(ColumnMenu);

        expect(screen.getByTitle("View options").textContent).toContain("View");
    });

    it("disables Accounts and Amount in auto and detail rows, which posting lines draw in", async () => {
        settings.journalRows = "auto";
        render(ColumnMenu);

        for (const label of ["Accounts", "Amount"]) {
            const box = screen.getByRole("checkbox", {name: label}) as HTMLInputElement;
            expect(box.disabled).toBe(true);
            expect(box.checked).toBe(true);
            expect(box.closest("label")?.getAttribute("title")).toContain("Posting lines");
        }
        expect((screen.getByRole("checkbox", {name: "Status"}) as HTMLInputElement).disabled).toBe(false);

        settings.journalRows = "compact";
        settings.journalAmounts = "debitCredit";
        await tick();
        expect((screen.getByRole("checkbox", {name: "Amount"}) as HTMLInputElement).disabled).toBe(true);
    });

    it("toggles Show every posting, which is the d key", () => {
        render(ColumnMenu);
        const toggle = screen.getByRole("checkbox", {name: /Show every posting/});

        toggle.click();
        expect(settings.journalDetail).toBe(true);
        expect(toggle.closest("label")?.textContent).toContain("d");
        toggle.click();
        expect(settings.journalDetail).toBe(false);
    });

    it("chooses the amounts: Signed, or Debit and credit", () => {
        render(ColumnMenu);

        screen.getByRole("radio", {name: "Debit and credit"}).click();
        expect(settings.journalAmounts).toBe("debitCredit");
        screen.getByRole("radio", {name: "Signed"}).click();
        expect(settings.journalAmounts).toBe("signed");
    });

    it("offers only the columns on cards, which never draw posting lines (plan 52 D18)", () => {
        settings.journalRows = "auto";
        settings.journalAmounts = "debitCredit";
        render(ColumnMenu, {props: {cards: true}});

        expect(screen.queryByRole("checkbox", {name: /Show every posting/})).toBeNull();
        expect(screen.queryByRole("radio", {name: "Debit and credit"})).toBeNull();
        for (const name of ["Accounts", "Amount"]) {
            expect((screen.getByRole("checkbox", {name}) as HTMLInputElement).disabled).toBe(false);
        }
    });
});
