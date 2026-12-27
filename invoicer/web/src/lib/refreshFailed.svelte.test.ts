// A live reload that fails: the page keeps its older answer and says so, and
// Retry asks again. Each page is mounted, so the notice can't be left out of one.
import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";

const nav = vi.hoisted(() => ({url: new URL("http://localhost/app/"), params: {} as Record<string, string>}));
vi.mock("$app/state", () => ({
    page: {
        get url() {
            return nav.url;
        },
        get params() {
            return nav.params;
        },
    },
}));
vi.mock("$app/navigation", () => ({goto: vi.fn(), beforeNavigate: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`}));

const api = vi.hoisted(() => ({customers: vi.fn(), customer: vi.fn(), invoices: vi.fn(), catalog: vi.fn(), snippets: vi.fn()}));
vi.mock("#lib/customers.js", async (original) => ({
    ...(await original<object>()),
    fetchCustomers: api.customers,
    fetchCustomer: api.customer,
}));
vi.mock("#lib/api.js", async (original) => ({...(await original<object>()), fetchInvoices: api.invoices}));
vi.mock("#lib/library.js", async (original) => ({...(await original<object>()), fetchCatalog: api.catalog, fetchSnippets: api.snippets}));

import CatalogPage from "../routes/catalog/+page.svelte";
import CustomerPage from "../routes/customers/[...path]/+page.svelte";
import CustomersPage from "../routes/customers/+page.svelte";
import InvoicesPage from "../routes/invoices/+page.svelte";
import SnippetsPage from "../routes/snippets/+page.svelte";
import {noteChange} from "./changes.svelte.js";
import {customerX, row} from "./components/customerFixtures.js";
import {entry} from "./components/fixtures.js";

const SNIPPET = {path: "snippets/Wire.md", title: "Wire", kind: "payment", aliases: [], body: "Pay by wire.", hash: "h1", used_by: []};
const CATALOG = {path: "Catalog.md", catalogs: [{path: "Catalog.md", title: "Catalog", hash: "h1", table: null, problems: []}]};

const PAGES = [
    {name: "the invoice list", page: InvoicesPage, fetch: api.invoices, answer: [entry({})], shown: "invoice-count", failed: "invoices-refresh-failed"},
    {name: "the customer list", page: CustomersPage, fetch: api.customers, answer: [row({})], shown: "customer-count", failed: "customers-refresh-failed"},
    {name: "a customer", page: CustomerPage, fetch: api.customer, answer: customerX(), shown: "customer-page", failed: "customer-refresh-failed"},
    {name: "the catalog", page: CatalogPage, fetch: api.catalog, answer: CATALOG, shown: "catalog-path", failed: "catalog-refresh-failed"},
    {name: "the snippets", page: SnippetsPage, fetch: api.snippets, answer: [SNIPPET], shown: "snippet-list", failed: "snippets-refresh-failed"},
];

describe("COMPONENT a failed live reload", () => {
    beforeEach(() => {
        for (const mock of Object.values(api)) mock.mockReset().mockResolvedValue([]);
        nav.params = {path: "customers/Customer X"};
        // What else a page asks for isn't answered here.
        vi.stubGlobal(
            "fetch",
            vi.fn(async () => new Response("{}", {status: 404}))
        );
    });

    it.each(PAGES)("$name says so and keeps what it shows; Retry asks again", async ({page, fetch, answer, shown, failed}) => {
        fetch.mockResolvedValue(answer);
        render(page);
        await waitFor(() => expect(screen.getByTestId(shown)).toBeTruthy());
        expect(screen.queryByTestId(failed)).toBeNull();

        fetch.mockRejectedValue(new Error("the server stopped"));
        noteChange([]);
        await waitFor(() => expect(screen.getByTestId(failed).textContent?.toLowerCase()).toContain("the server stopped"));
        expect(screen.getByTestId(shown)).toBeTruthy();

        fetch.mockResolvedValue(answer);
        await fireEvent.click(screen.getByRole("button", {name: "Retry"}));
        await waitFor(() => expect(screen.queryByTestId(failed)).toBeNull());
        expect(screen.getByTestId(shown)).toBeTruthy();
    });
});
