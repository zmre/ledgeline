// The customer list, mounted: a row per customer with what it owes, overdue
// flagged, its last payment, and a click anywhere opening it.
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import CustomerList from "./CustomerList.svelte";
import {row} from "./customerFixtures.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import {swipeOpen} from "#ui/components/swipe/swipeOpen.svelte.js";
import {swipe, swipeLayer} from "#ui/testing/swipe.js";

const href = (r: {path: string}) => `/app/customers/${r.path.replace(/\.md$/, "")}`;

describe("COMPONENT CustomerList", () => {
    it("shows each customer's balance, overdue flag and last payment", () => {
        render(CustomerList, {
            href,
            newHref: "/app/customers/new",
            customers: [
                row({}),
                row({
                    path: "customers/Fabrikam.md",
                    title: "Fabrikam",
                    account: {balance: [], overdue: 0, oldest_overdue: null, last_payment: {date: "2026-10-20", amount: "$2,900.00"}},
                }),
                row({
                    path: "customers/Fred Smith.md",
                    title: "Fred Smith",
                    kind: "person",
                    billing: {note: "customers/Customer X.md", name: "Customer X", email: "fred@customerx.com", phone: null, address: null},
                    account: {balance: [], overdue: 0, oldest_overdue: null, last_payment: null},
                }),
            ],
        });
        const rows = screen.getAllByTestId("customer-row");
        expect(rows.map((r) => r.dataset.path)).toEqual(["customers/Contoso.md", "customers/Fabrikam.md", "customers/Fred Smith.md"]);
        const contoso = within(rows[0]);
        expect(contoso.getByRole("link", {name: "Contoso"}).getAttribute("href")).toBe("/app/customers/customers/Contoso");
        expect(contoso.getByText("$2,000.00")).toBeDefined();
        expect(contoso.getByTestId("overdue-badge").getAttribute("title")).toBe("The oldest was due 2026-11-14");
        expect(contoso.getByText("$1,000.00 on 2026-11-05")).toBeDefined();
        const fabrikam = within(rows[1]);
        expect(fabrikam.queryByTestId("overdue-badge")).toBeNull();
        expect(fabrikam.getByText("$2,900.00 on 2026-10-20")).toBeDefined();
        const fred = within(rows[2]);
        expect(fred.getByText("Person")).toBeDefined();
        expect(fred.getByText("· bills Customer X")).toBeDefined();
    });

    it("opens a customer from a click on its row, not from its link", async () => {
        const onOpen = vi.fn();
        render(CustomerList, {href, newHref: "/new", onOpen, customers: [row({}), row({path: "customers/Fabrikam.md", title: "Fabrikam"})]});
        const rows = screen.getAllByTestId("customer-row");
        await fireEvent.click(within(rows[1]).getByText("ap@contoso.example"));
        expect(onOpen).toHaveBeenCalledOnce();
        expect(onOpen.mock.calls[0][0].title).toBe("Fabrikam");
        const link = within(rows[0]).getByRole("link", {name: "Contoso"});
        link.addEventListener("click", (e) => e.preventDefault());
        await fireEvent.click(link);
        expect(onOpen).toHaveBeenCalledOnce();
    });

    it("says how to add the first one", () => {
        render(CustomerList, {href, newHref: "/app/customers/new", customers: []});
        const empty = screen.getByTestId("customer-list-empty");
        expect(within(empty).getByRole("heading", {name: "No customers yet"})).toBeDefined();
        const button = within(empty).getByRole("link", {name: "New customer"});
        expect(button.getAttribute("href")).toBe("/app/customers/new");
        expect(button.className).toContain("btn-primary");
    });
});

describe("COMPONENT CustomerList sorting and filters (PLAN 5b)", () => {
    it("sorts by name, owed, overdue and last payment, with aria-sort", async () => {
        const onSort = vi.fn();
        render(CustomerList, {href, newHref: "/app/customers/new", customers: [row({})], shown: {sort: "owed", dir: "desc"}, onSort});
        const sortable = screen.getAllByRole("columnheader").filter((h) => h.querySelector("button") !== null);
        expect(sortable.map((h) => [h.textContent?.replace(/[↑↓↕]/g, "").trim(), h.getAttribute("aria-sort")])).toEqual([
            ["Name", "none"],
            ["Owed", "descending"],
            ["Overdue", "none"],
            ["Last payment", "none"],
        ]);
        await fireEvent.click(screen.getByRole("button", {name: "Last payment"}));
        expect(onSort).toHaveBeenCalledExactlyOnceWith("last-payment");
    });

    it("says nothing matches when filtered", () => {
        render(CustomerList, {href, newHref: "/app/customers/new", customers: [], filtered: true, onClear: vi.fn()});
        expect(screen.queryByTestId("customer-list-empty")).toBeNull();
        expect(screen.getByTestId("customer-list-no-match")).toBeDefined();
    });
});

describe("COMPONENT CustomerList keys (PLAN 5k)", () => {
    listenForKeys();

    it("opens the customer under the cursor, and sorts by the sortable columns in turn", async () => {
        const onOpen = vi.fn();
        const onSort = vi.fn();
        render(CustomerList, {
            href,
            newHref: "/app/customers/new",
            customers: [row({}), row({path: "customers/Fabrikam.md", title: "Fabrikam"})],
            onOpen,
            onSort,
            shown: {sort: "last-payment", dir: "desc"},
        });
        await press("G");
        await press("o");
        expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({title: "Fabrikam"}));
        // The last sortable column wraps to the first.
        await press("s");
        expect(onSort).toHaveBeenLastCalledWith("name");
    });
});

// Touch-only, below `md` (plan 51 phase 4): cards that swipe.
describe("COMPONENT CustomerList cards", () => {
    afterEach(() => swipeOpen.set(null));

    const noEmail = () =>
        row({
            path: "customers/Fabrikam.md",
            title: "Fabrikam",
            billing: {note: "customers/Fabrikam.md", name: "Fabrikam", email: null, phone: null, address: null},
        });

    it("swipes right for New invoice, left for Edit and Email (when there is an address)", async () => {
        const onStep = vi.fn();
        render(CustomerList, {href, newHref: "/app/customers/new", customers: [row({}), noEmail()], cards: true, onStep});
        const [contoso, fabrikam] = screen.getAllByTestId("customer-card");
        expect(
            within(contoso)
                .getAllByRole("link")
                .map((a) => a.textContent)
        ).toEqual(["Contoso"]);

        await swipe(swipeLayer(within(contoso).getByRole("link")), 50, 250);
        expect(onStep).toHaveBeenLastCalledWith(expect.objectContaining({title: "Contoso"}), "new-invoice");

        await swipe(swipeLayer(within(contoso).getByRole("link")), 300, 50);
        expect(
            within(contoso)
                .getAllByRole("button")
                .map((b) => b.textContent)
        ).toEqual(["Edit", "Email"]);
        await fireEvent.click(within(contoso).getByRole("button", {name: "Email Contoso"}));
        expect(onStep).toHaveBeenLastCalledWith(expect.objectContaining({title: "Contoso"}), "email");

        await swipe(swipeLayer(within(fabrikam).getByRole("link")), 300, 50);
        expect(
            within(fabrikam)
                .getAllByRole("button")
                .map((b) => b.textContent)
        ).toEqual(["Edit"]);
    });
});
