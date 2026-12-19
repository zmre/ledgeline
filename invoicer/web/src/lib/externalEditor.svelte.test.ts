// `E` in the invoicer: it neither fires nor shows unless the external editor
// is available AND the page has a file to open, and it sends the file behind
// what's on screen (an invoice row, a customer, a template, a time entry at
// its line). Each open's answer is a brief notice; a refusal stays up.
import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {SvelteSet} from "svelte/reactivity";
import {createRawSnippet} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import type {ExternalEditorStatus} from "#ui/externalEditor/externalEditor.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import CustomerList from "#lib/components/CustomerList.svelte";
import EditorNotice from "#lib/components/EditorNotice.svelte";
import InvoiceList from "#lib/components/InvoiceList.svelte";
import TemplateList from "#lib/components/TemplateList.svelte";
import {row} from "#lib/components/customerFixtures.js";
import {entry as invoiceEntry} from "#lib/components/fixtures.js";
import type {TemplateListEntry} from "#lib/templates.js";
import {listenForKeys, press} from "#lib/testing/keys.js";
import EntryTable from "#lib/time/entries/EntryTable.svelte";
import {groupByDay} from "#lib/time/entries/group.js";
import {entry as timeEntry} from "#lib/time/testing.js";
import {EDITOR_KEY, editorBinding, editorNotice, externalEditor, openBody, OPENED_NOTICE_MS} from "./externalEditor.svelte.js";

vi.mock("$app/paths", () => ({resolve: (path: string, params: Record<string, string> = {}) => `/app${path.replace("[number]", params.number ?? "")}`}));

const ON: ExternalEditorStatus = {supported: true, enabled: true, available: true, program: "/usr/bin/nvim", problem: null};
const OFF: ExternalEditorStatus = {...ON, enabled: false, available: false};

const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), {status, headers: {"Content-Type": "application/json"}});
let answer: () => Response;
const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>(() => Promise.resolve(answer()));
/** The bodies sent to the open route, in order. */
const opened = (): unknown[] =>
    fetchMock.mock.calls.filter(([url]) => url === "/api/external-editor/open").map(([, init]) => JSON.parse(String(init?.body)) as unknown);

async function settle(): Promise<void> {
    for (let i = 0; i < 10; i++) await tick();
    await vi.waitFor(() => expect(externalEditor.opening).toBe(false));
}

beforeEach(() => {
    vi.stubGlobal("fetch", fetchMock);
    fetchMock.mockClear();
    answer = () => json(200, {file: "invoices/x.md", line: 1});
    externalEditor.status = ON;
});

afterEach(() => {
    editorNotice.dismiss();
    externalEditor.status = null;
    vi.unstubAllGlobals();
    vi.useRealTimers();
});

describe("UNIT editorBinding", () => {
    afterEach(() => keymap.reset());

    it("is capital E, labelled for the help sheet, once per press, never in a field", () => {
        const binding = editorBinding("Invoice", () => ({path: "a.md"}));
        expect(binding).toMatchObject({keys: "E", label: "Open in your editor", group: "Invoice", once: true});
        expect(binding.fields).toBeUndefined();
        expect(EDITOR_KEY).toBe("E");
    });

    it("stays off while the editor isn't available, even with a file", () => {
        externalEditor.status = OFF;
        expect(editorBinding("Invoice", () => ({path: "a.md"})).enabled?.()).toBe(false);
        externalEditor.status = null;
        expect(editorBinding("Invoice", () => ({path: "a.md"})).enabled?.()).toBe(false);
    });

    it("stays off with no file, and a press then sends nothing", async () => {
        const binding = editorBinding("Templates", () => null);
        expect(binding.enabled?.()).toBe(false);
        binding.run();
        await settle();
        expect(opened()).toEqual([]);
    });

    it("sends what is current at the press", async () => {
        let target = {path: "customers/Contoso.md"};
        const binding = editorBinding("Customer", () => target);
        expect(binding.enabled?.()).toBe(true);
        binding.run();
        await settle();
        target = {path: "customers/Fabrikam.md"};
        binding.run();
        await settle();
        expect(opened()).toEqual([{path: "customers/Contoso.md"}, {path: "customers/Fabrikam.md"}]);
    });

    it("builds a relative body: a template's books-rooted slash goes, a line is at least 1", () => {
        expect(openBody({path: "/invoices/tpl/modern.html"})).toEqual({path: "invoices/tpl/modern.html"});
        expect(openBody({path: "time/pat/2026-11.timedot", line: 20})).toEqual({path: "time/pat/2026-11.timedot", line: 20});
        expect(openBody({path: "a.md", line: 0})).toEqual({path: "a.md", line: 1});
    });
});

describe("COMPONENT the open's notice", () => {
    it("says what opened, briefly", async () => {
        render(EditorNotice);
        answer = () => json(200, {file: "invoices/2026-11-10 Customer X Invoice 105.md", line: 1});
        editorBinding("Invoice", () => ({path: "invoices/2026-11-10 Customer X Invoice 105.md"})).run();
        await settle();
        const notice = await screen.findByTestId("external-editor-notice");
        expect(notice.textContent).toContain("Opened invoices/2026-11-10 Customer X Invoice 105.md at line 1.");
        expect(screen.getByRole("status")).toBeDefined();
        expect(editorNotice.current?.tone).toBe("info");
    });

    it("hides a success after a few seconds", async () => {
        vi.useFakeTimers();
        editorBinding("Invoice", () => ({path: "a.md"})).run();
        await vi.waitFor(() => expect(editorNotice.current?.tone).toBe("info"));
        vi.advanceTimersByTime(OPENED_NOTICE_MS + 1);
        expect(editorNotice.current).toBeNull();
    });

    it("shows the engine's reason as an error, until dismissed", async () => {
        render(EditorNotice);
        answer = () => json(404, {error: "invoices/gone.md isn't a file in the books folder", code: "not-found"});
        editorBinding("Invoice", () => ({path: "invoices/gone.md"})).run();
        await settle();
        const alert = await screen.findByRole("alert");
        expect(alert.textContent).toContain("invoices/gone.md isn't a file in the books folder");
        expect(editorNotice.current?.tone).toBe("error");
    });
});

describe("COMPONENT E on each list", () => {
    listenForKeys();

    it("the invoice list: the cursored invoice's markdown, nothing without a cursor", async () => {
        render(InvoiceList, {href: () => "#", invoices: [invoiceEntry({}), invoiceEntry({path: "invoices/b.md", number: "106"})]});
        await press("E");
        await settle();
        expect(opened()).toEqual([]);
        await press("j");
        await press("j");
        (document.activeElement as HTMLElement).blur();
        await press("E");
        await settle();
        expect(opened()).toEqual([{path: "invoices/b.md"}]);
    });

    it("the invoice list: nothing while the editor is off", async () => {
        externalEditor.status = OFF;
        render(InvoiceList, {href: () => "#", invoices: [invoiceEntry({})]});
        await press("j");
        await press("E");
        await settle();
        expect(opened()).toEqual([]);
    });

    it("the customer list: the cursored customer's note", async () => {
        render(CustomerList, {
            href: () => "#",
            newHref: "/app/customers/new",
            customers: [row({path: "customers/Contoso.md", title: "Contoso"}), row({path: "customers/Fabrikam.md", title: "Fabrikam"})],
        });
        await press("j");
        await press("E");
        await settle();
        expect(opened()).toEqual([{path: "customers/Contoso.md"}]);
    });

    it("the template list: the template's file, but nothing for a starter not copied in", async () => {
        const template = (over: Partial<TemplateListEntry>): TemplateListEntry => ({
            path: "/invoices/tpl/mine.html",
            name: "Mine",
            kinds: ["invoice"],
            starter: false,
            installed: true,
            hash: "h1",
            extends: null,
            base_version: null,
            overrides: [],
            used_by: [],
            ...over,
        });
        render(TemplateList, {
            entries: [template({}), template({path: "/invoices/tpl/classic.html", name: "Classic", starter: true, installed: false, hash: null})],
            href: () => "#",
        });
        await press("j");
        await press("E");
        await settle();
        expect(opened()).toEqual([{path: "invoices/tpl/mine.html"}]);
        await press("j");
        await press("E");
        await settle();
        expect(opened()).toHaveLength(1);
    });

    it("time entries: the entry's file at its line", async () => {
        const rows = [timeEntry({id: "time/pat/2026-11.timedot@20"}), timeEntry({id: "time/pat/2026-11.timedot@24", line: 24, date: "2026-11-25"})];
        render(EntryTable, {
            groups: groupByDay(rows),
            grouping: "day",
            selected: new SvelteSet<string>(),
            editing: null,
            lockedNotice: null,
            editor: createRawSnippet(() => ({render: () => "<div></div>"})),
            onEdit: vi.fn(),
            onDelete: vi.fn(),
            onToggle: vi.fn(),
            onToggleRange: vi.fn(),
        });
        await press("j");
        await press("j");
        await press("E");
        await settle();
        expect(opened()).toEqual([{path: "time/pat/2026-11.timedot", line: 24}]);
    });

    it("a held E opens once", async () => {
        render(CustomerList, {href: () => "#", newHref: "/app/customers/new", customers: [row({path: "customers/Contoso.md"})]});
        await press("j");
        await press("E");
        await press("E", document.body, {repeat: true});
        await settle();
        expect(opened()).toHaveLength(1);
    });
});
