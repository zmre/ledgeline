// The invoice list, mounted: every row links to its invoice, overdue due
// dates stand out, and an empty books folder offers New invoice.
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import InvoiceList from "./InvoiceList.svelte";
import {entry} from "./fixtures.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {swipeOpen} from "#ui/components/swipe/swipeOpen.svelte.js";
import {swipe, swipeLayer} from "#ui/testing/swipe.js";

const href = (doc: {number: string | null}) => `/app/invoices/${doc.number}`;

describe("COMPONENT InvoiceList", () => {
    it("shows one row per document, linked by number, with the server's total", () => {
        render(InvoiceList, {
            href,
            invoices: [
                entry({}),
                entry({
                    path: "b.md",
                    number: "106",
                    invoicee: {...entry({}).invoicee, name: "Wingtip"},
                    total: "$2,400.00",
                    overdue: true,
                    due_date: "2026-08-31",
                }),
                entry({path: "c.md", number: "108", status: "draft", open: false, paid: null, doc_type: "estimate"}),
            ],
        });
        const rows = screen.getAllByTestId("invoice-row");
        expect(rows.map((r) => r.dataset.number)).toEqual(["105", "106", "108"]);
        const first = within(rows[0]);
        expect(first.getByRole("link", {name: "105"}).getAttribute("href")).toBe("/app/invoices/105");
        expect(first.getByText("Customer X")).toBeDefined();
        expect(first.getByText("$8,350.00")).toBeDefined();
        expect(first.getByTestId("status-badge").textContent).toBe("Open");

        const overdue = within(rows[1]);
        expect(overdue.getByTestId("status-badge").textContent).toBe("Overdue");
        expect(overdue.getByText("2026-08-31").className).toContain("text-error-text");

        const draft = within(rows[2]);
        expect(draft.getByTestId("status-badge").textContent).toBe("Draft");
        expect(draft.getByText("Estimate")).toBeDefined();
    });

    it("flags a document with errors", () => {
        render(InvoiceList, {href, invoices: [entry({problems: {errors: 2, warnings: 0}})]});
        expect(screen.getByText("2 errors")).toBeDefined();
    });

    it("opens an invoice from a click anywhere on its row, but not from a link in it", async () => {
        const onOpen = vi.fn();
        render(InvoiceList, {href, onOpen, invoices: [entry({}), entry({path: "b.md", number: "106"})]});
        const rows = screen.getAllByTestId("invoice-row");
        await fireEvent.click(within(rows[1]).getByText("$8,350.00"));
        expect(onOpen).toHaveBeenCalledOnce();
        expect(onOpen.mock.calls[0][0].number).toBe("106");
        // The number's own link is the keyboard's way in (Tab, Enter): one link per row, nothing nested.
        const link = within(rows[0]).getByRole("link", {name: "105"});
        link.addEventListener("click", (e) => e.preventDefault());
        await fireEvent.click(link);
        expect(onOpen).toHaveBeenCalledOnce();
        expect(within(rows[0]).getAllByRole("link")).toHaveLength(1);
        expect(rows[0].getAttribute("role")).toBeNull();
    });

    it("offers the editor's New invoice when there are none", () => {
        render(InvoiceList, {href, invoices: [], newHref: "/app/new"});
        const empty = screen.getByTestId("invoice-list-empty").textContent ?? "";
        expect(empty).toContain("No invoices yet");
        expect(screen.getByTestId("invoice-list-new").getAttribute("href")).toBe("/app/new");
        expect(empty).not.toContain("ledgeline-invoicer");
        expect(screen.getByTestId("invoice-list-new").className).toContain("btn-primary");
        expect(screen.queryByTestId("invoice-list")).toBeNull();
    });
});

describe("COMPONENT InvoiceList sorting and filters", () => {
    it("sorts from its headers: a button each, aria-sort on the column", async () => {
        const onSort = vi.fn();
        render(InvoiceList, {href, invoices: [entry({})], shown: {sort: "total", dir: "desc"}, onSort});
        const headers = screen.getAllByRole("columnheader");
        expect(headers.map((h) => h.getAttribute("aria-sort"))).toEqual(["none", "none", "none", "none", "descending", "none"]);
        await fireEvent.click(screen.getByRole("button", {name: "Due"}));
        expect(onSort).toHaveBeenCalledExactlyOnceWith("due");
    });

    it("keeps plain headers without onSort", () => {
        render(InvoiceList, {href, invoices: [entry({})]});
        expect(screen.queryAllByRole("button", {name: "Number"})).toHaveLength(0);
    });

    it("tints overdue rows", () => {
        render(InvoiceList, {href, invoices: [entry({}), entry({path: "b.md", number: "106", overdue: true})]});
        const rows = screen.getAllByTestId("invoice-row");
        expect(rows[0].dataset.overdue).toBeUndefined();
        expect(rows[1].dataset.overdue).toBe("true");
        expect(rows[1].className).toContain("bg-error");
    });

    it("says nothing matches when filtered, with Clear filters, not the first-invoice card", async () => {
        const onClear = vi.fn();
        render(InvoiceList, {href, invoices: [], filtered: true, onClear});
        expect(screen.queryByTestId("invoice-list-empty")).toBeNull();
        expect(screen.getByTestId("invoice-list-no-match").textContent).toContain("No invoices match");
        await fireEvent.click(screen.getByTestId("invoice-list-clear"));
        expect(onClear).toHaveBeenCalledOnce();
    });
});

describe("COMPONENT InvoiceList keys", () => {
    listenForKeys();

    const three = () => [entry({}), entry({path: "b.md", number: "106"}), entry({path: "c.md", number: "108"})];
    const cursored = () => screen.getAllByTestId("invoice-row").findIndex((r) => r.hasAttribute("data-cursor"));

    it("moves a cursor with j and k, focusing the row's link, and jumps with g g and G", async () => {
        render(InvoiceList, {href, invoices: three()});
        expect(cursored()).toBe(-1);
        await press("j");
        expect(cursored()).toBe(0);
        await vi.waitFor(() => expect(document.activeElement).toBe(screen.getByRole("link", {name: "105"})));
        (document.activeElement as HTMLElement).blur();
        await press("j");
        await press("j");
        await press("j");
        expect(cursored()).toBe(2);
        await press("k");
        expect(cursored()).toBe(1);
        await press("g");
        await press("g");
        expect(cursored()).toBe(0);
        await press("G");
        expect(cursored()).toBe(2);
        await press("Escape");
        expect(cursored()).toBe(-1);
    });

    it("moves the cursor with ↓ and ↑ too, the sheet listing only j and k", async () => {
        render(InvoiceList, {href, invoices: three()});
        await press("ArrowDown");
        await press("ArrowDown");
        expect(cursored()).toBe(1);
        await press("ArrowUp", document.activeElement as HTMLElement);
        expect(cursored()).toBe(0);
        const rows = keymap.help.find((section) => section.group === "Invoices")?.rows.map((r) => r.keys) ?? [];
        expect(rows.slice(0, 2)).toEqual(["j", "k"]);
        expect(rows).not.toContain("ArrowDown");
    });

    it("opens the cursored invoice with o, and with Enter inside the list", async () => {
        const onOpen = vi.fn();
        render(InvoiceList, {href, invoices: three(), onOpen});
        await press("j");
        await press("j");
        await press("o");
        expect(onOpen).toHaveBeenLastCalledWith(expect.objectContaining({number: "106"}));
        await press("Enter", screen.getByRole("link", {name: "106"}));
        expect(onOpen).toHaveBeenCalledTimes(2);
        // Enter outside the list is the focused control's own.
        await press("Enter");
        expect(onOpen).toHaveBeenCalledTimes(2);
    });

    it("sorts by the next column with s and flips the order with S", async () => {
        const onSort = vi.fn();
        render(InvoiceList, {href, invoices: three(), onSort, shown: {sort: "date", dir: "desc"}});
        await press("s");
        expect(onSort).toHaveBeenLastCalledWith("due");
        await press("S");
        expect(onSort).toHaveBeenLastCalledWith("date");
    });

    it("has no sort keys without onSort", async () => {
        render(InvoiceList, {href, invoices: three()});
        expect(await press("s")).toBe(true);
    });
});

// Touch-only, below `md`: the page passes `cards`, and each
// card swipes for the steps #lib/rowSwipes.ts picks by status.
describe("COMPONENT InvoiceList cards", () => {
    afterEach(() => swipeOpen.set(null));

    const cards = () => [
        entry({}),
        entry({path: "d.md", number: "108", status: "draft", open: false, paid: null}),
        entry({path: "v.md", number: "103", status: "void", open: false}),
    ];
    const card = (number: string): HTMLElement => {
        const found = screen.getAllByTestId("invoice-card").find((c) => c.dataset.number === number);
        if (found === undefined) throw new Error(`no card ${number}`);
        return found;
    };
    const layerOf = (number: string): HTMLElement => swipeLayer(within(card(number)).getByRole("link"));

    it("shows a card per invoice, its number the one link, a tap opening it", async () => {
        const onOpen = vi.fn();
        render(InvoiceList, {href, onOpen, invoices: cards(), cards: true});
        expect(screen.queryByTestId("invoice-list")).toBeNull();
        expect(screen.getAllByTestId("invoice-card").map((c) => c.dataset.number)).toEqual(["105", "108", "103"]);
        const first = within(card("105"));
        expect(first.getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual(["/app/invoices/105"]);
        expect(first.getByText("$8,350.00")).toBeDefined();
        expect(first.getByTestId("status-badge").textContent).toBe("Open");
        await fireEvent.click(first.getByText("Customer X"));
        expect(onOpen).toHaveBeenCalledOnce();
    });

    it("swipes right for the next step: a draft sends, a sent invoice shares", async () => {
        const onStep = vi.fn();
        render(InvoiceList, {href, invoices: cards(), cards: true, onStep});
        await swipe(layerOf("108"), 50, 250);
        await swipe(layerOf("105"), 50, 250);
        expect(onStep.mock.calls.map(([doc, step]) => [doc.number, step])).toEqual([
            ["108", "send"],
            ["105", "share"],
        ]);
    });

    it("reveals Edit and Delete on a draft, Edit and Void on a sent one, one card open at a time", async () => {
        const onStep = vi.fn();
        render(InvoiceList, {href, invoices: cards(), cards: true, onStep});
        await swipe(layerOf("108"), 300, 50);
        const draft = within(card("108"));
        expect(draft.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Edit invoice 108", "Delete draft invoice 108"]);

        await swipe(layerOf("105"), 300, 50);
        expect(within(card("108")).queryByRole("button")).toBeNull();
        await fireEvent.click(within(card("105")).getByRole("button", {name: "Void invoice 105"}));
        expect(onStep).toHaveBeenLastCalledWith(expect.objectContaining({number: "105"}), "void");
        // A void invoice has nothing to reveal.
        await swipe(layerOf("103"), 300, 50);
        expect(within(card("103")).queryByRole("button")).toBeNull();
    });

    it("doesn't swipe without onStep", async () => {
        render(InvoiceList, {href, invoices: cards(), cards: true});
        await swipe(layerOf("108"), 300, 50);
        expect(within(card("108")).queryByRole("button")).toBeNull();
    });
});
