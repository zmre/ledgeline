// The root layout asks for the external editor's status once books are
// open (so `E` works on every page from the start, not only after a visit to
// Settings), and not while none are.
import {render} from "@testing-library/svelte";
import {createRawSnippet} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";

const books = vi.hoisted(() => ({answer: (): Promise<unknown> => new Promise(() => {})}));
vi.mock("$app/state", () => ({
    page: {url: new URL("http://localhost/app/invoices"), route: {id: "/invoices"}, params: {}, state: {}},
}));
vi.mock("$app/navigation", () => ({goto: vi.fn(), afterNavigate: vi.fn(), beforeNavigate: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`, asset: (path: string) => `/app/${path}`}));
vi.mock("#lib/api.js", async (original) => ({
    ...(await original<object>()),
    ensureSession: () => Promise.resolve(),
    fetchBooks: () => books.answer(),
}));
vi.mock("#ui/events/live.js", () => ({listenForChanges: () => () => {}}));

import {externalEditor} from "#lib/externalEditor.svelte.js";
import Layout from "./+layout.svelte";

const STATUS = {supported: true, enabled: true, available: true, program: "/usr/bin/nvim", problem: null};
const fetchMock = vi.fn((url: string) =>
    url === "/api/external-editor" ? Promise.resolve(new Response(JSON.stringify(STATUS), {status: 200})) : Promise.reject(new Error("offline"))
);
const statusAsks = (): number => fetchMock.mock.calls.filter(([url]) => url === "/api/external-editor").length;

const mountLayout = () => render(Layout, {props: {children: createRawSnippet(() => ({render: () => "<p>page</p>"}))}});

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    fetchMock.mockClear();
    externalEditor.status = null;
});

afterEach(() => {
    vi.unstubAllGlobals();
    externalEditor.status = null;
});

describe("COMPONENT the root layout and the external editor", () => {
    it("asks for the status once the books are open", async () => {
        books.answer = () => Promise.resolve({journal: "/books/books.journal", basis: "accrual", documents: 0, customers: 0, nextNumber: "101"});
        mountLayout();
        await vi.waitFor(() => expect(externalEditor.available).toBe(true));
        expect(statusAsks()).toBe(1);
    });

    it("doesn't ask while no books are open", async () => {
        books.answer = () => new Promise(() => {});
        mountLayout();
        await new Promise((done) => setTimeout(done, 20));
        expect(statusAsks()).toBe(0);
        expect(externalEditor.status).toBeNull();
    });
});
