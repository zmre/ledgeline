// Settings → Accounts, mounted the way Ledgeline hosts it: the shared editor
// (`#ui/accounts`, plan 57 R5) over a fake engine. The editor's own behaviour
// is covered in packages/ui; this covers the host: the listing loads through
// the store, writes go to the right routes with the right bodies, the seeding
// effect doesn't feed itself (the shape that once froze the app, see
// `routes/effectLatch.test.ts`), and "Not now" lands in the per-ledger pref.

import {accountsStore} from "#lib/accounts/accountsStore.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import AccountsPanel from "./AccountsPanel.svelte";

const entry = (index: number, name: string, tags: {name: string; value: string}[], note = "") => ({
    journalId: "accounts.journal",
    index,
    line: index + 1,
    name,
    tags,
    note,
});

const FILE = {
    journalId: "accounts.journal",
    label: "accounts.journal",
    revision: "rev-1",
    writable: true,
    accounts: [
        entry(0, "assets:bank:checking", [{name: "type", value: "A"}]),
        entry(1, "expenses:food", [], "groceries"),
        entry(2, "transfers", [{name: "clearing", value: ""}]),
        entry(3, "transfers:cc", []),
    ],
};
const LISTING = {editable: true, canCreateFile: false, createFileName: "accounts.journal", files: [FILE]};
const NAMES = ["assets:bank:checking", "expenses:food", "expenses:not-yet-declared", "transfers", "transfers:cc", "transfers:bank"];

let saves: {method: string; url: string; body: unknown}[] = [];

beforeEach(async () => {
    await connectFakeEngine({"/api/accounts": LISTING});
    const routed = globalThis.fetch;
    saves = [];
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (init?.method === "PUT" && url.includes("/api/accounts")) {
            saves.push({method: init.method, url, body: JSON.parse(String(init.body)) as unknown});
            return Promise.resolve(new Response(JSON.stringify(FILE), {status: 200}));
        }
        return routed(input, init);
    });
    // Loaded through `ensureListing`, not `reload`, so the panel's own
    // `onServerReady` finds the same (nonce, url) key already served.
    await accountsStore.ensureListing(FAKE_ENGINE, settings.serverNonce);
});

afterEach(() => vi.unstubAllGlobals());

async function open(name: string): Promise<HTMLElement> {
    const row = screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === name) as HTMLElement;
    await fireEvent.click(within(row).getByTestId("accounts-row-open"));
    return screen.getByTestId("accounts-sheet");
}

async function moneyTab(sheet: HTMLElement): Promise<HTMLInputElement> {
    await fireEvent.click(within(sheet).getByTestId("accounts-tab-money"));
    return within(sheet).getByTestId("accounts-clearing-box") as HTMLInputElement;
}

describe("COMPONENT Settings → Accounts", () => {
    it("mounts without a self-feeding effect", () => {
        expect(() => {
            render(AccountsPanel, {accountNames: NAMES});
            flushSync();
        }).not.toThrow();
    });

    it("lists every known account, declared or not", () => {
        render(AccountsPanel, {accountNames: NAMES});
        const names = screen.getAllByTestId("accounts-row").map((row) => row.dataset.account);
        expect(names).toEqual(expect.arrayContaining(NAMES));
        const undeclared = screen.getAllByTestId("accounts-row").find((row) => row.dataset.account === "expenses:not-yet-declared");
        expect(undeclared?.textContent).toContain("undeclared");
    });

    it("seeds the sheet from a declared account, and keeps typing across a re-render", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("assets:bank:checking");
        expect(within(sheet).getByRole("radio", {name: /Asset/}).getAttribute("aria-checked")).toBe("true");

        const display = within(sheet).getByPlaceholderText("Checking") as HTMLInputElement;
        await fireEvent.input(display, {target: {value: "Main checking"}});
        flushSync();
        expect((within(sheet).getByPlaceholderText("Checking") as HTMLInputElement).value).toBe("Main checking");
        expect(within(sheet).getByTestId("accounts-dirty")).toBeDefined();
    });

    it("declares an undeclared account in the listed file", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("expenses:not-yet-declared");
        await fireEvent.click(within(sheet).getByRole("radio", {name: /Expense/}));
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await vi.waitFor(() => expect(saves).toHaveLength(1));
        expect(saves[0]?.url).toBe(`${FAKE_ENGINE}/api/accounts/accounts.journal`);
        expect(saves[0]?.body).toEqual({
            revision: "rev-1",
            edits: [{kind: "declare", name: "expenses:not-yet-declared", tags: [{name: "type", value: "X"}], note: ""}],
        });
    });

    it("writes clearing: on the directive when ticked, after the type", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("assets:bank:checking");
        const box = await moneyTab(sheet);
        expect(box.checked).toBe(false);
        await fireEvent.click(box);
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await vi.waitFor(() => expect(saves).toHaveLength(1));
        expect(saves[0]?.body).toMatchObject({
            revision: "rev-1",
            edits: [
                {
                    kind: "replace",
                    index: 0,
                    tags: [
                        {name: "type", value: "A"},
                        {name: "clearing", value: ""},
                    ],
                },
            ],
        });
    });

    it("removes clearing: when unticked", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("transfers");
        const box = await moneyTab(sheet);
        expect(box.checked).toBe(true);
        expect(within(sheet).queryByTestId("accounts-clearing-inherited")).toBeNull();
        await fireEvent.click(box);
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await vi.waitFor(() => expect(saves).toHaveLength(1));
        expect(saves[0]?.body).toMatchObject({edits: [{kind: "replace", index: 2, tags: []}]});
    });

    it("shows a subaccount's inherited clearing read-only, declared or not", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        for (const name of ["transfers:cc", "transfers:bank"]) {
            const sheet = await open(name);
            const box = await moneyTab(sheet);
            expect(box.checked).toBe(true);
            expect(box.disabled).toBe(true);
            expect(within(sheet).getByTestId("accounts-clearing-inherited").textContent).toContain("Inherited from transfers");
            await fireEvent.click(
                within(screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === name) as HTMLElement).getByTestId("accounts-row-open")
            );
        }
    });

    it("stages a removal behind Save rather than deleting immediately", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("expenses:food");
        await fireEvent.click(within(sheet).getByTestId("accounts-tab-advanced"));
        await fireEvent.click(within(sheet).getByTestId("accounts-remove-toggle"));
        expect(within(sheet).getByTestId("accounts-removal-warning")).toBeDefined();
        await fireEvent.click(within(sheet).getByTestId("accounts-remove-toggle"));
        expect(within(sheet).queryByTestId("accounts-removal-warning")).toBeNull();
        expect(saves).toHaveLength(0);
    });

    it("refuses a known tag set twice in the tag table", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("assets:bank:checking");
        await fireEvent.click(within(sheet).getByTestId("accounts-tab-advanced"));
        await fireEvent.click(within(sheet).getByTestId("accounts-add-tag"));
        const names = within(sheet).getAllByTestId("accounts-tag-name");
        await fireEvent.input(names[names.length - 1] as HTMLElement, {target: {value: "type"}});
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        expect(within(sheet).getByTestId("accounts-client-errors").textContent).toContain("set twice");
        expect(saves).toHaveLength(0);
    });

    it("keeps a dismissed suggestion in the per-ledger pref", async () => {
        render(AccountsPanel, {accountNames: NAMES});
        const sheet = await open("assets:bank:checking");
        const card = within(sheet)
            .getAllByTestId("accounts-suggestion")
            .find((c) => c.dataset.rule === "S3") as HTMLElement;
        await fireEvent.click(within(card).getByTestId("accounts-suggestion-dismiss"));
        expect(settings.dismissedSuggestions).toContain("S3 assets:bank:checking");
    });
});
