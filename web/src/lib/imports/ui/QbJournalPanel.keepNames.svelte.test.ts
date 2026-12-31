// The QuickBooks panel's naming modes: the Rename / Keep switch, keep mode's
// type table, and the optional Account List.
//
// Real store over a stubbed `fetch`, as `QbJournalPanel.svelte.test.ts`
// does, and for its reason. Every test uses its own `stageId`: the store is
// a module singleton that fetches once per stage.

import {settings} from "#lib/stores/settings.svelte.js";
import {bookUnmapped} from "#lib/testing/bookFixture.js";
import {FAKE_ENGINE, journalInfoBody} from "#lib/testing/fakeEngine.js";
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import QbJournalPanel from "./QbJournalPanel.svelte";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

type FetchCall = [string, RequestInit | undefined];

/**
 * A fake engine whose answers can change mid-test: `table` is read on every
 * request, by the end of the path. An answer that is a function is given the
 * request's body.
 */
async function engine(table: Record<string, unknown>): Promise<ReturnType<typeof vi.fn>> {
    const fetchMock = vi.fn((url: string, init?: RequestInit) => {
        const all: Record<string, unknown> = {"/version": "1.52", "/api/journal": journalInfoBody(), ...table};
        const path = url.split("?", 1)[0] ?? url;
        const key = Object.keys(all).find((route) => url.endsWith(route)) ?? Object.keys(all).find((route) => path.endsWith(route));
        const body = key === undefined ? undefined : all[key];
        if (body === undefined) return Promise.resolve(new Response(`no route for ${url}`, {status: 404}));
        if (typeof body === "function") return Promise.resolve(json((body as (asked: Record<string, unknown>) => unknown)(JSON.parse(String(init?.body)))));
        return Promise.resolve(body instanceof Response ? body : json(body));
    });
    vi.stubGlobal("fetch", fetchMock);
    if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
    return fetchMock;
}

function base(stageId: string): Record<string, unknown> {
    return {
        stageId,
        transactionCount: 2,
        postingCount: 4,
        dateFormat: {format: "%m/%d/%Y", ambiguous: false},
        sample: [],
        idMatches: null,
        canKeep: true,
        defaultMode: "keep",
    };
}

const KEEP_ACCOUNTS = [
    {
        source: "6000 Sales and Marketing",
        name: "6000 Sales and Marketing",
        parentOnly: true,
        type: "X",
        typeSource: "list",
        qbType: "Expenses",
        detailType: "Advertising/Promotional",
        tags: [{name: "kpi", value: "sales-marketing"}],
        note: "",
    },
    {
        source: "(Legacy) Petty Cash",
        name: "Legacy Petty Cash",
        parentOnly: false,
        type: null,
        typeSource: null,
        qbType: null,
        detailType: null,
        tags: [],
        note: "",
    },
];

function previewKeep(stageId: string): Record<string, unknown> {
    return {
        ...base(stageId),
        mode: "keep",
        unmappedAccounts: KEEP_ACCOUNTS.map((account) => account.source),
        keep: {accounts: KEEP_ACCOUNTS, declared: [], aliased: 0, sanitized: [{from: "(Legacy) Petty Cash", to: "Legacy Petty Cash"}]},
    };
}

function previewRename(stageId: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
    return {...base(stageId), mode: "rename", unmappedAccounts: ["3000 Member Equity"], sources: [bookUnmapped("3000 Member Equity")], ...extra};
}

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT QbJournalPanel — the naming mode", () => {
    it("offers both modes, marks the suggested one, and reads the other mode's preview on a switch", async () => {
        const stageId = "mode-1";
        await engine({
            [`/qb-journal/${stageId}/preview`]: ({mode}: {mode?: string}) => (mode === "rename" ? previewRename(stageId) : previewKeep(stageId)),
        });
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-name-mode")).toBeTruthy());

        const keep = screen.getByTestId("qb-mode-keep") as HTMLInputElement;
        const rename = screen.getByTestId("qb-mode-rename") as HTMLInputElement;
        expect(keep.checked).toBe(true);
        expect(screen.getByTestId("qb-name-mode").textContent).toContain("(suggested)");
        expect(screen.getByTestId("qb-keep")).toBeTruthy();
        expect(screen.queryByTestId("qb-unmapped")).toBeNull();

        await fireEvent.change(rename);

        await vi.waitFor(() => expect(screen.getByTestId("qb-unmapped")).toBeTruthy());
        expect(screen.queryByTestId("qb-keep")).toBeNull();
        expect(screen.getByText("1 name needs an account first.")).toBeDefined();
    });

    it("offers no switch for a source with no names of its own to keep", async () => {
        const stageId = "mode-2";
        await engine({[`/qb-journal/${stageId}/preview`]: previewRename(stageId, {canKeep: false, defaultMode: "rename"})});
        render(QbJournalPanel, {props: {stageId, format: "qif", accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-unmapped")).toBeTruthy());
        expect(screen.queryByTestId("qb-name-mode")).toBeNull();
        expect(screen.queryByTestId("qb-account-list")).toBeNull();
    });
});

describe("COMPONENT QbJournalPanel — keep mode's type table", () => {
    it("lists every account with its suggested type, names the ones it had to change, and waits for every type", async () => {
        const stageId = "keep-1";
        await engine({[`/qb-journal/${stageId}/preview`]: previewKeep(stageId)});
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-keep")).toBeTruthy());

        const rows = screen.getAllByTestId("qb-keep-row");
        expect(rows).toHaveLength(2);
        expect(rows[0]?.textContent).toContain("6000 Sales and Marketing");
        expect(rows[0]?.textContent).toContain("(parent)");
        expect(rows[0]?.textContent).toContain("Account List");
        expect(rows[0]?.textContent).toContain("kpi: sales-marketing");
        expect((within(rows[0] as HTMLElement).getByTestId("qb-keep-type") as HTMLSelectElement).value).toBe("X");
        expect(screen.getByTestId("qb-keep-sanitized").textContent).toContain("(Legacy) Petty Cash → Legacy Petty Cash");

        expect(screen.getByTestId("qb-keep-untyped").textContent).toContain("1 account still need");
        expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(true);
        expect(screen.getByText("Pick a type for every account above first.")).toBeDefined();
    });

    it("drops the list's tags when another type is picked", async () => {
        const stageId = "keep-2";
        await engine({[`/qb-journal/${stageId}/preview`]: previewKeep(stageId)});
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-keep")).toBeTruthy());
        const [first] = screen.getAllByTestId("qb-keep-row");
        await fireEvent.change(within(first as HTMLElement).getByTestId("qb-keep-type"), {target: {value: "A"}});
        const row = screen.getAllByTestId("qb-keep-row")[0];
        expect(row?.textContent).not.toContain("kpi: sales-marketing");
        expect(row?.textContent).toContain("you");
    });

    it("starts at a type that is only a guess, and says so beside Import", async () => {
        const stageId = "keep-4";
        const accounts = [KEEP_ACCOUNTS[0], {...KEEP_ACCOUNTS[1], type: "X", typeSource: "sign"}];
        const preview = previewKeep(stageId);
        await engine({[`/qb-journal/${stageId}/preview`]: {...preview, unmappedAccounts: [], keep: {...(preview.keep as object), accounts}}});
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-keep-guessed")).toBeTruthy());

        const guess = within(screen.getAllByTestId("qb-keep-row")[1] as HTMLElement).getByTestId("qb-keep-type") as HTMLSelectElement;
        expect(document.activeElement).toBe(guess);
        expect(screen.getByTestId("qb-import-note").textContent).toContain("1 type is a guess, which goes in as shown.");
        await fireEvent.change(guess, {target: {value: "C"}});
        expect(screen.queryByTestId("qb-keep-guessed")).toBeNull();
        expect(screen.getByTestId("qb-import-note").textContent).toContain("Nothing is written until you press Import.");
    });

    it("sends every account with its type along with the import, once each has one", async () => {
        const stageId = "keep-3";
        const table: Record<string, unknown> = {
            // What the engine does with the types: an account that has one is no longer in the way.
            [`/qb-journal/${stageId}/preview`]: ({mapping}: {mapping?: Record<string, unknown>}) => ({
                ...previewKeep(stageId),
                unmappedAccounts: KEEP_ACCOUNTS.map((account) => account.source).filter((source) => mapping?.[source] === undefined),
            }),
            "/api/import/qb-journal/commit": {
                imported: 2,
                updated: 0,
                idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
                ordering: {inOrder: true, files: []},
            },
        };
        const fetchMock = await engine(table);
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-keep")).toBeTruthy());

        const second = screen.getAllByTestId("qb-keep-row")[1] as HTMLElement;
        await fireEvent.change(within(second).getByTestId("qb-keep-type"), {target: {value: "C"}});
        expect(screen.queryByTestId("qb-keep-untyped")).toBeNull();
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));
        await fireEvent.click(screen.getByTestId("qb-commit"));

        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        const call = (fetchMock.mock.calls as unknown as FetchCall[]).find(([url]) => url.endsWith("/api/import/qb-journal/commit"));
        expect(JSON.parse(call?.[1]?.body as string)).toEqual({
            stageId,
            mode: "keep",
            mapping: {
                "6000 Sales and Marketing": {account: "6000 Sales and Marketing", type: "X"},
                "(Legacy) Petty Cash": {account: "Legacy Petty Cash", type: "C"},
            },
        });
    });
});

describe("COMPONENT QbJournalPanel — the Account List", () => {
    it("uploads a picked file and shows how it lines up with the export", async () => {
        const stageId = "list-1";
        const table: Record<string, unknown> = {
            [`/qb-journal/${stageId}/preview`]: previewKeep(stageId),
            [`/qb-journal/${stageId}/account-list`]: {fileName: "account-list.xlsx", accounts: 49},
        };
        const fetchMock = await engine(table);
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-account-list")).toBeTruthy());
        expect(screen.getByTestId("qb-account-list-pick").textContent).toContain("Add Account List");

        table[`/qb-journal/${stageId}/preview`] = {
            ...previewKeep(stageId),
            accountList: {fileName: "account-list.xlsx", accounts: 49, unused: ["1310 Prepaid Insurance"], missing: ["6999 Uncategorized Expense"]},
        };
        const input = screen.getByTestId("qb-account-list-input") as HTMLInputElement;
        const file = new File(["xlsx bytes"], "account-list.xlsx");
        Object.defineProperty(input, "files", {value: [file], configurable: true});
        await fireEvent.change(input);

        await vi.waitFor(() => expect(screen.getByTestId("qb-account-list-summary")).toBeTruthy());
        expect(screen.getByTestId("qb-account-list-summary").textContent).toBe(
            "49 accounts in account-list.xlsx; 1 not used by this export; 1 export account missing from it."
        );
        expect(screen.getByTestId("qb-account-list-missing").textContent).toContain("6999 Uncategorized Expense");
        expect(screen.getByTestId("qb-account-list-pick").textContent).toContain("Replace");
        const call = (fetchMock.mock.calls as unknown as FetchCall[]).find(([url]) => url.endsWith("/account-list"));
        expect(new Headers(call?.[1]?.headers).get("X-Ledgeline-Filename")).toBe("account-list.xlsx");
    });

    it("shows the list's type beside each account to map in rename mode", async () => {
        const stageId = "list-2";
        await engine({
            [`/qb-journal/${stageId}/preview`]: previewRename(stageId, {
                defaultMode: "rename",
                accountList: {fileName: "account-list.csv", accounts: 49, unused: [], missing: []},
                listTypes: {"3000 Member Equity": {type: "E", qbType: "Equity", detailType: "Owner's Equity", tags: [], note: ""}},
            }),
        });
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-unmapped-list-type")).toBeTruthy());
        expect(screen.getByTestId("qb-unmapped-list-type").textContent).toContain("The Account List says: Equity (Owner's Equity)");
    });
});
