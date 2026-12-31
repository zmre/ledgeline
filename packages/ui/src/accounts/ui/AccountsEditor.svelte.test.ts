// The shared accounts editor, mounted with a fake host: the table, the
// inline sheet, saves, suggestions, bulk, rename, and the keys. The book is
// invented, shaped like the design mockups' `data.js`.
import {cleanup, fireEvent, render, screen, within} from "@testing-library/svelte";
import {flushSync, tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {IS_MAC} from "#ui/keys/chord.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import type {AccountsApi, AccountsEditorConfig, Outcome} from "../api";
import type {AccountFile, AccountInfo, AccountListing, RenamePreview} from "../types";
import AccountsEditor from "./AccountsEditor.svelte";

afterEach(() => keymap.reset());

function info(name: string, over: Partial<AccountInfo> = {}): AccountInfo {
    return {
        name,
        type: null,
        typeSource: "none",
        typeFrom: null,
        postings: 4,
        first: "2026-01-02",
        last: "2026-11-30",
        figure: null,
        spark: null,
        sparkKind: "bar",
        virtualOnly: false,
        allOnes: false,
        assertions: false,
        timeSource: false,
        commodities: ["$"],
        invoiceTagged: false,
        billTagged: false,
        netZero: false,
        closed: null,
        recentTags: [],
        goal: null,
        nameHint: null,
        ...over,
    };
}

const entry = (index: number, name: string, tags: Record<string, string> = {}, note = "") => ({
    journalId: "accounts.journal",
    index,
    line: index + 3,
    name,
    tags: Object.entries(tags).map(([n, value]) => ({name: n, value})),
    note,
});

const FILE: AccountFile = {
    journalId: "accounts.journal",
    label: "accounts.journal",
    revision: "rev-1",
    writable: true,
    accounts: [
        entry(0, "assets:bank:checking", {type: "C"}),
        entry(1, "assets:receivable", {type: "A"}),
        entry(2, "assets:receivable:alder-co"),
        entry(3, "expenses:hosting", {type: "X", issection: "opex"}),
        entry(4, "expenses:software"),
        entry(5, "transfers", {clearing: ""}),
        entry(6, "transfers:cc"),
    ],
};

const LISTING: AccountListing = {
    editable: true,
    canCreateFile: false,
    createFileName: "accounts.journal",
    files: [FILE],
    accounts: [
        info("assets:bank:checking", {type: "C", typeSource: "own", figure: {label: "Balance", value: "$8,412.37"}, spark: [1, 2, 3], sparkKind: "line"}),
        info("assets:receivable:alder-co", {type: "A", typeSource: "inherited", typeFrom: "assets:receivable", invoiceTagged: true}),
        info("expenses:hosting", {type: "X", typeSource: "own"}),
        info("expenses:software", {type: "X", typeSource: "name"}),
        info("expenses:travel", {type: "X", typeSource: "name"}),
        info("habits:meditate", {postings: 64, virtualOnly: true, allOnes: true, commodities: []}),
    ],
};

function fakeApi(over: Partial<AccountsApi> = {}): AccountsApi & {calls: {saveFile: unknown[]; saveFiles: unknown[]; rename: unknown[]}} {
    const calls = {saveFile: [] as unknown[], saveFiles: [] as unknown[], rename: [] as unknown[]};
    const ok = <T>(value: T): Promise<Outcome<T>> => Promise.resolve({ok: true, value});
    const preview: RenamePreview = {
        from: "expenses:software",
        to: "expenses:saas",
        transactions: 3,
        postings: 4,
        declarations: 1,
        added: 0,
        files: [{journalId: "main.journal", label: "main.journal", changes: 4}],
        leftBehind: 1,
        merge: false,
        carriedTags: [],
        droppedComments: [],
        warnings: [],
        outsideFiles: [],
        base: "base-1",
    };
    return {
        calls,
        saveFile: (journalId, body) => {
            calls.saveFile.push({journalId, body});
            return ok(FILE);
        },
        saveFiles: (body) => {
            calls.saveFiles.push(body);
            return ok([FILE]);
        },
        rename: (request) => {
            calls.rename.push(request);
            return ok({...preview, to: request.to});
        },
        createFile: () => ok({journalId: "accounts.journal", label: "accounts.journal", includedAs: "include accounts.journal", mainJournalId: "main.journal"}),
        ...over,
    };
}

function config(over: Partial<AccountsEditorConfig> = {}): AccountsEditorConfig {
    return {app: "ledgeline", keyGroup: "Accounts", today: "2026-12-07", dismissed: [], onDismiss: vi.fn(), reload: vi.fn(), ...over};
}

function mount(over: {api?: ReturnType<typeof fakeApi>; config?: Partial<AccountsEditorConfig>; listing?: AccountListing} = {}) {
    const api = over.api ?? fakeApi();
    const cfg = config(over.config);
    render(AccountsEditor, {listing: over.listing ?? LISTING, api, config: cfg});
    return {api, cfg};
}

function press(key: string, init: KeyboardEventInit = {}): void {
    const event = new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true, ...init});
    document.body.dispatchEvent(event);
    keymap.handle(event);
    flushSync();
}

async function openRow(name: string): Promise<HTMLElement> {
    const row = screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === name) as HTMLElement;
    await fireEvent.click(within(row).getByTestId("accounts-row-open"));
    return screen.getByTestId("accounts-sheet");
}

describe("COMPONENT AccountsEditor", () => {
    it("mounts without a self-feeding effect and lists every account, declared or not", () => {
        expect(() => {
            mount();
            flushSync();
        }).not.toThrow();
        const names = screen.getAllByTestId("accounts-row").map((row) => row.dataset.account);
        expect(names).toContain("expenses:travel");
        expect(names).toContain("transfers:cc");
    });

    it("keeps the balance out of the table, and shows it where one account is open", async () => {
        mount();
        expect(screen.getAllByRole("columnheader").map((th) => th.textContent?.trim())).toEqual(["Select", "Account", "Type", "Tracker", "Last used", "Tags"]);
        expect(screen.getByTestId("accounts-editor-table").textContent).not.toContain("$8,412.37");
        const sheet = await openRow("assets:bank:checking");
        expect(within(sheet).getByTestId("accounts-summary").textContent).toContain("$8,412.37");
    });

    it("opens a row in place with its summary and type, and closes on Escape", async () => {
        mount();
        const sheet = await openRow("assets:bank:checking");
        expect(sheet.dataset.account).toBe("assets:bank:checking");
        expect(within(sheet).getByTestId("accounts-summary").textContent).toContain("Cash");
        const asset = within(sheet).getByRole("radio", {name: /Asset/});
        expect(asset.getAttribute("aria-checked")).toBe("true");
        press("Escape");
        expect(screen.queryByTestId("accounts-sheet")).toBeNull();
    });

    it("previews and saves an edit to one line", async () => {
        const {api, cfg} = mount();
        const sheet = await openRow("assets:bank:checking");
        await fireEvent.input(within(sheet).getByPlaceholderText("Checking"), {target: {value: "Checking"}});
        expect(within(sheet).getByTestId("accounts-dirty")).toBeDefined();
        expect(within(sheet).getByTestId("accounts-directive").querySelector("[data-diff='ins']")?.textContent).toBe("name: Checking");

        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await tick();
        expect(api.calls.saveFile).toEqual([
            {
                journalId: "accounts.journal",
                body: {
                    revision: "rev-1",
                    edits: [
                        {
                            kind: "replace",
                            index: 0,
                            tags: [
                                {name: "type", value: "C"},
                                {name: "name", value: "Checking"},
                            ],
                            note: "",
                        },
                    ],
                },
            },
        ]);
        expect(cfg.reload).toHaveBeenCalled();
    });

    it("refuses a note that would read back as a tag, before any request", async () => {
        const {api} = mount();
        const sheet = await openRow("expenses:hosting");
        await fireEvent.input(within(sheet).getByPlaceholderText("Free text after the tags"), {target: {value: "see: invoice 12"}});
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        expect(within(sheet).getByTestId("accounts-client-errors").textContent).toContain("read back as a tag");
        expect(api.calls.saveFile).toEqual([]);
    });

    it("writes clearing: from the checkbox, and shows an inherited one greyed", async () => {
        const {api} = mount();
        let sheet = await openRow("transfers:cc");
        await fireEvent.click(within(sheet).getByTestId("accounts-tab-money"));
        const inherited = within(sheet).getByTestId("accounts-clearing-box") as HTMLInputElement;
        expect(inherited.checked).toBe(true);
        expect(inherited.disabled).toBe(true);
        press("Escape");

        sheet = await openRow("expenses:software");
        await fireEvent.click(within(sheet).getByTestId("accounts-tab-money"));
        await fireEvent.click(within(sheet).getByTestId("accounts-clearing-box"));
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await tick();
        expect(api.calls.saveFile[0]).toMatchObject({body: {edits: [{kind: "replace", index: 4, tags: [{name: "clearing", value: ""}]}]}});
    });

    it("applies the first suggestion with `a`, and remembers Not now through the host", async () => {
        const {cfg} = mount();
        const sheet = await openRow("expenses:software");
        expect(
            within(sheet)
                .getAllByTestId("accounts-suggestion")
                .map((s) => s.dataset.rule)
        ).toEqual(["S1", "S8"]);
        press("a");
        expect(
            within(sheet)
                .getByRole("radio", {name: /Expense/})
                .getAttribute("aria-checked")
        ).toBe("true");
        await fireEvent.click(within(sheet).getAllByTestId("accounts-suggestion-dismiss")[0] as HTMLElement);
        expect(cfg.onDismiss).toHaveBeenCalledWith("S8 expenses:software");
    });

    it("saves S4's parent edit with the account, in one request", async () => {
        const {api} = mount();
        const sheet = await openRow("assets:receivable:alder-co");
        const s4 = within(sheet)
            .getAllByTestId("accounts-suggestion")
            .find((s) => s.dataset.rule === "S4") as HTMLElement;
        await fireEvent.click(within(s4).getByTestId("accounts-suggestion-apply"));
        expect(within(sheet).getByText("and assets:receivable:")).toBeDefined();
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await tick();
        expect(api.calls.saveFiles).toEqual([
            {
                files: [
                    {
                        journalId: "accounts.journal",
                        revision: "rev-1",
                        edits: [
                            {kind: "replace", index: 2, tags: [], note: ""},
                            {
                                kind: "replace",
                                index: 1,
                                tags: [
                                    {name: "type", value: "A"},
                                    {name: "kpi", value: "receivable"},
                                ],
                                note: "",
                            },
                        ],
                    },
                ],
            },
        ]);
    });

    it("stages a removal behind Save", async () => {
        const {api} = mount();
        const sheet = await openRow("expenses:hosting");
        press("Backspace", {metaKey: IS_MAC, ctrlKey: !IS_MAC});
        expect(within(sheet).getByTestId("accounts-removal-warning")).toBeDefined();
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await tick();
        expect(api.calls.saveFile[0]).toEqual({journalId: "accounts.journal", body: {revision: "rev-1", edits: [{kind: "delete", index: 3}]}});
    });

    it("lets a staged removal be taken back with the button that staged it", async () => {
        mount();
        const sheet = await openRow("expenses:hosting");
        await fireEvent.click(within(sheet).getByTestId("accounts-tab-advanced"));
        const toggle = within(sheet).getByTestId("accounts-remove-toggle") as HTMLButtonElement;
        await fireEvent.click(toggle);
        expect(toggle.textContent).toContain("Keep the declaration");
        expect(toggle.disabled).toBe(false);
        await fireEvent.click(toggle);
        expect(within(sheet).queryByTestId("accounts-removal-warning")).toBeNull();
    });

    it("moves with j and k, opens with Enter, and switches tabs with digits", async () => {
        mount();
        press("j");
        press("j");
        press("Enter");
        await tick();
        const sheet = screen.getByTestId("accounts-sheet");
        expect(sheet.dataset.account).toBe("assets:receivable");
        press("2");
        expect(within(sheet).getByTestId("accounts-money")).toBeDefined();
        press("4");
        expect(within(sheet).getByTestId("accounts-advanced")).toBeDefined();
        press("]");
        await tick();
        expect(screen.getByTestId("accounts-sheet").dataset.account).toBe("assets:receivable:alder-co");
    });

    it("hides Tracking in Ledgeline unless the account looks like a tracker, and always shows it in Reporter", async () => {
        mount();
        let sheet = await openRow("expenses:hosting");
        expect(within(sheet).queryByTestId("accounts-tab-tracking")).toBeNull();
        press("Escape");
        sheet = await openRow("habits:meditate");
        expect(within(sheet).getByTestId("accounts-tab-tracking")).toBeDefined();
        // T rules are Reporter's: no Save as a tracker here.
        expect(within(sheet).queryByTestId("accounts-suggestions")).toBeNull();
    });

    it("offers Save as a tracker in Reporter, and it writes at once", async () => {
        const {api} = mount({config: {app: "reporter"}});
        const sheet = await openRow("habits:meditate");
        press("T");
        await tick();
        expect(api.calls.saveFile[0]).toMatchObject({body: {edits: [{kind: "declare", name: "habits:meditate", tags: [{name: "track", value: "check"}]}]}});
        expect(sheet).toBeDefined();
    });

    it("bulk-sets a tag across the selection, showing pending chips, in one save", async () => {
        const {api} = mount();
        for (const name of ["expenses:hosting", "expenses:software", "expenses:travel"]) {
            const row = screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === name) as HTMLElement;
            await fireEvent.click(within(row).getByTestId("accounts-row-select"));
        }
        const bar = screen.getByTestId("accounts-bulkbar");
        await fireEvent.change(within(bar).getByTestId("accounts-bulk-value"), {target: {value: "opex"}});
        expect(screen.getAllByTestId("accounts-pending-chip")).toHaveLength(2);
        expect(within(bar).getByTestId("accounts-bulk-summary").textContent).toContain("2 lines change, 1 new");
        await fireEvent.click(within(bar).getByTestId("accounts-bulk-save"));
        await tick();
        expect(api.calls.saveFiles).toHaveLength(1);
        expect(screen.queryByTestId("accounts-bulkbar")).toBeNull();
    });

    // A Spanish book nothing declares: the engine's hints name what each
    // account is, and one button declares them all.
    describe("unsaved edits", () => {
        const dirtied = async (): Promise<HTMLElement> => {
            const sheet = await openRow("assets:bank:checking");
            await fireEvent.input(within(sheet).getByPlaceholderText("Checking"), {target: {value: "Everyday"}});
            return sheet;
        };

        it("asks once before Escape discards them", async () => {
            mount();
            await dirtied();
            press("Escape");
            expect(screen.getByTestId("accounts-confirm-discard").textContent).toContain("Discard your changes?");
            press("Escape");
            expect(screen.queryByTestId("accounts-sheet")).toBeNull();
        });

        it("asks when the open row's name is clicked, and Keep editing keeps them", async () => {
            mount();
            const sheet = await dirtied();
            const row = screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === "assets:bank:checking") as HTMLElement;
            await fireEvent.click(within(row).getByTestId("accounts-row-open"));
            await fireEvent.click(within(sheet).getByText("Keep editing"));
            expect(screen.queryByTestId("accounts-confirm-discard")).toBeNull();
            expect((within(sheet).getByPlaceholderText("Checking") as HTMLInputElement).value).toBe("Everyday");
        });

        it("closes without asking after a saved removal", async () => {
            mount();
            const sheet = await openRow("expenses:hosting");
            press("Backspace", {metaKey: IS_MAC, ctrlKey: !IS_MAC});
            await fireEvent.click(within(sheet).getByTestId("accounts-save"));
            await tick();
            expect(screen.queryByTestId("accounts-sheet")).toBeNull();
        });

        it("keeps the open account listed when the filter or view no longer matches it", async () => {
            mount();
            const sheet = await dirtied();
            await fireEvent.input(screen.getByTestId("accounts-filter"), {target: {value: "hosting"}});
            await fireEvent.click(screen.getByTestId("accounts-view-trackers"));
            expect(document.contains(sheet)).toBe(true);
            expect((within(sheet).getByPlaceholderText("Checking") as HTMLInputElement).value).toBe("Everyday");
        });
    });

    describe("when the journal changes under an open sheet", () => {
        /** The listing after an outside edit: `accounts` for the file's declarations, at a new revision. */
        const reread = (accounts: AccountFile["accounts"]): AccountListing => ({...LISTING, files: [{...FILE, revision: "rev-2", accounts}]});
        const kpiAdded = FILE.accounts.map((a) => (a.name === "expenses:hosting" ? {...a, tags: [...a.tags, {name: "kpi", value: "hosting"}]} : a));
        const oneAbove = [entry(0, "assets:savings"), ...FILE.accounts.map((a) => ({...a, index: a.index + 1, line: a.line + 1}))];

        const openHosting = async () => {
            const api = fakeApi();
            const {rerender} = render(AccountsEditor, {listing: LISTING, api, config: config()});
            const sheet = await openRow("expenses:hosting");
            const type = (value: string) => fireEvent.input(within(sheet).getByPlaceholderText("Hosting"), {target: {value}});
            return {api, rerender, sheet, type};
        };
        const save = async (sheet: HTMLElement): Promise<void> => {
            await fireEvent.click(within(sheet).getByTestId("accounts-save"));
            await tick();
        };

        it("shows an outside change in a clean sheet, and keeps it on the next save", async () => {
            const {api, rerender, sheet, type} = await openHosting();
            await rerender({listing: reread(kpiAdded)});
            expect(within(sheet).getByTestId("accounts-directive").textContent).toContain("kpi: hosting");
            await type("Servers");
            await save(sheet);
            expect(api.calls.saveFile[0]).toMatchObject({
                body: {revision: "rev-2", edits: [{tags: expect.arrayContaining([{name: "kpi", value: "hosting"}])}]},
            });
        });

        it("saves edits begun before the change against the revision they began from", async () => {
            const {api, rerender, sheet, type} = await openHosting();
            await type("Servers");
            await rerender({listing: reread(kpiAdded)});
            expect((within(sheet).getByPlaceholderText("Hosting") as HTMLInputElement).value).toBe("Servers");
            await save(sheet);
            expect(api.calls.saveFile[0]).toMatchObject({body: {revision: "rev-1", edits: [{index: 3}]}});
        });

        it("keeps edits and follows the declaration when only its line moved", async () => {
            const {api, rerender, sheet, type} = await openHosting();
            await type("Servers");
            await rerender({listing: reread(oneAbove)});
            expect((within(sheet).getByPlaceholderText("Hosting") as HTMLInputElement).value).toBe("Servers");
            await save(sheet);
            expect(api.calls.saveFile[0]).toMatchObject({body: {revision: "rev-2", edits: [{index: 4}]}});
        });

        it("keeps edits to an account whose declaration was deleted, against the old revision", async () => {
            const {api, rerender, sheet, type} = await openHosting();
            await type("Servers");
            await rerender({listing: {...reread(FILE.accounts.filter((a) => a.name !== "expenses:hosting")), accounts: []}});
            expect(document.contains(sheet)).toBe(true);
            await save(sheet);
            expect(api.calls.saveFile[0]).toMatchObject({body: {revision: "rev-1", edits: [{index: 3}]}});
        });

        it("does not write a suggestion's edit over a parent that changed", async () => {
            const api = fakeApi();
            const {rerender} = render(AccountsEditor, {listing: LISTING, api, config: config()});
            const sheet = await openRow("assets:receivable:alder-co");
            const s4 = within(sheet)
                .getAllByTestId("accounts-suggestion")
                .find((s) => s.dataset.rule === "S4") as HTMLElement;
            await fireEvent.click(within(s4).getByTestId("accounts-suggestion-apply"));
            await rerender({listing: reread(FILE.accounts.map((a) => (a.name === "assets:receivable" ? {...a, note: "outside"} : a)))});
            await save(sheet);
            expect(api.calls.saveFiles[0]).toMatchObject({files: [{revision: "rev-1"}]});
        });

        it("saves twice in a row before the listing is read again", async () => {
            const saved: AccountFile = {...FILE, revision: "rev-saved"};
            const api = fakeApi();
            api.saveFile = (journalId, body) => {
                api.calls.saveFile.push({journalId, body});
                return Promise.resolve({ok: true, value: saved});
            };
            mount({api});
            const sheet = await openRow("expenses:hosting");
            await fireEvent.input(within(sheet).getByPlaceholderText("Hosting"), {target: {value: "One"}});
            await save(sheet);
            await fireEvent.input(within(sheet).getByPlaceholderText("Hosting"), {target: {value: "Two"}});
            await save(sheet);
            expect(api.calls.saveFile[1]).toMatchObject({body: {revision: "rev-saved"}});
        });
    });

    describe("Enter and Space on a focused control", () => {
        const focusIn = async (name: string, testid: string): Promise<{sheet: HTMLElement; control: HTMLElement}> => {
            const sheet = await openRow(name);
            const control = within(sheet).getByTestId(testid);
            control.focus();
            return {sheet, control};
        };

        it("press it, not the row under the cursor", async () => {
            mount();
            press("j");
            const {sheet} = await focusIn("expenses:hosting", "accounts-tab-money");
            press("Enter");
            expect(within(sheet).getByTestId("accounts-money")).toBeDefined();
            within(sheet).getByTestId("accounts-tab-advanced").focus();
            press(" ");
            expect(within(sheet).getByTestId("accounts-advanced")).toBeDefined();
            expect(screen.queryByTestId("accounts-bulkbar")).toBeNull();
        });

        it("Space ticks the focused row's own checkbox", () => {
            mount();
            press("j");
            const row = screen.getAllByTestId("accounts-row").find((r) => r.dataset.account === "transfers") as HTMLElement;
            within(row).getByTestId("accounts-row-select").focus();
            press(" ");
            expect(row.getAttribute("aria-selected")).toBe("true");
            expect(screen.getByTestId("accounts-bulkbar").textContent).toContain("1 selected");
        });

        it("act on the cursor's row again once a key has moved the cursor", async () => {
            mount();
            const tab = screen.getByTestId("accounts-view-all");
            await fireEvent.click(tab);
            tab.focus();
            press("j");
            press("Enter");
            expect(screen.getByTestId("accounts-sheet").dataset.account).toBe("assets:bank:checking");
        });
    });

    it("never bulk-writes a value from another tag's list", async () => {
        const {api} = mount();
        press("j");
        press(" ");
        const pick = (id: string, value: string) => fireEvent.change(screen.getByTestId(id), {target: {value}});
        await pick("accounts-bulk-key", "issection");
        await pick("accounts-bulk-value", "opex");
        expect(screen.getByTestId("accounts-pending-chip").textContent).toContain("issection: opex");
        await pick("accounts-bulk-key", "type");
        expect(screen.getByTestId("accounts-pending-chip").textContent).not.toContain("opex");
        expect((screen.getByTestId("accounts-bulk-save") as HTMLButtonElement).disabled).toBe(true);

        // The same through a typed tag name.
        await pick("accounts-bulk-key", "other");
        await fireEvent.input(screen.getByTestId("accounts-bulk-value"), {target: {value: "opex"}});
        await fireEvent.input(screen.getByTestId("accounts-bulk-other"), {target: {value: "type"}});
        expect((screen.getByTestId("accounts-bulk-save") as HTMLButtonElement).disabled).toBe(true);
        press("s", {metaKey: IS_MAC, ctrlKey: !IS_MAC});
        expect(api.calls.saveFiles).toEqual([]);
    });

    describe("names that are types in another language", () => {
        const hinted: AccountListing = {
            ...LISTING,
            accounts: [
                ...LISTING.accounts,
                info("Ingresos:Cursos", {nameHint: {account: "Ingresos", type: "R", word: "Ingresos", languages: ["Spanish"]}}),
                info("Activo:Caja", {nameHint: {account: "Activo:Caja", type: "C", word: "Caja", languages: ["Spanish", "Portuguese"]}}),
            ],
        };

        it("lists each account with the type its name gives, and declares them all in one save", async () => {
            const {api, cfg} = mount({listing: hinted});
            const offer = screen.getByTestId("accounts-type-offer");
            expect(
                within(offer)
                    .getAllByTestId("accounts-type-offer-line")
                    .map((line) => line.textContent?.replace(/\s+/g, " ").trim())
            ).toEqual(["Activo:Caja → Cash (Spanish or Portuguese)", "Ingresos → Revenue (Spanish)"]);
            await fireEvent.click(within(offer).getByTestId("accounts-type-offer-declare"));
            await tick();
            expect(api.calls.saveFiles).toEqual([
                {
                    files: [
                        {
                            journalId: "accounts.journal",
                            revision: "rev-1",
                            edits: [
                                {kind: "declare", name: "Activo:Caja", tags: [{name: "type", value: "C"}], note: ""},
                                {kind: "declare", name: "Ingresos", tags: [{name: "type", value: "R"}], note: ""},
                            ],
                        },
                    ],
                },
            ]);
            expect(cfg.reload).toHaveBeenCalled();
        });

        it("puts every line aside with Not now, and shows nothing without hints", async () => {
            const {cfg} = mount({listing: hinted});
            await fireEvent.click(screen.getByTestId("accounts-type-offer-dismiss"));
            expect(cfg.onDismiss).toHaveBeenCalledWith("S10 Activo:Caja");
            expect(cfg.onDismiss).toHaveBeenCalledWith("S10 Ingresos");
            cleanup();
            mount();
            expect(screen.queryByTestId("accounts-type-offer")).toBeNull();
        });
    });

    it("selects with space and clears with Escape", () => {
        mount();
        press("j");
        press(" ");
        expect(screen.getByTestId("accounts-bulkbar").textContent).toContain("1 selected");
        press("Escape");
        expect(screen.queryByTestId("accounts-bulkbar")).toBeNull();
    });

    it("renames after a preview, against the preview's base", async () => {
        const {api} = mount();
        const sheet = await openRow("expenses:software");
        await fireEvent.click(within(sheet).getByTestId("accounts-rename-open"));
        const dialog = screen.getByTestId("accounts-rename");
        await fireEvent.input(within(dialog).getByTestId("accounts-rename-to"), {target: {value: "expenses:saas"}});
        await fireEvent.submit(dialog);
        await tick();
        expect(screen.getByTestId("accounts-rename-preview").textContent).toContain("4 postings in 3 transactions");
        expect(screen.getByTestId("accounts-rename-preview").textContent).toContain("left as written");
        await fireEvent.submit(dialog);
        await tick();
        expect(api.calls.rename).toEqual([
            {from: "expenses:software", to: "expenses:saas", apply: false},
            {from: "expenses:software", to: "expenses:saas", apply: true, base: "base-1"},
        ]);
        expect(screen.queryByTestId("accounts-rename")).toBeNull();
    });

    it("opens the renamed account once the reloaded listing has it", async () => {
        const reload = vi.fn();
        const {rerender} = render(AccountsEditor, {listing: LISTING, api: fakeApi(), config: config({reload})});
        const sheet = await openRow("expenses:software");
        await fireEvent.click(within(sheet).getByTestId("accounts-rename-open"));
        const dialog = screen.getByTestId("accounts-rename");
        await fireEvent.input(within(dialog).getByTestId("accounts-rename-to"), {target: {value: "expenses:saas"}});
        await fireEvent.submit(dialog);
        await tick();
        await fireEvent.submit(dialog);
        await vi.waitFor(() => expect(reload).toHaveBeenCalled());
        await tick();
        const renamed = <T extends {name: string}>(item: T): T => (item.name === "expenses:software" ? {...item, name: "expenses:saas"} : item);
        await rerender({listing: {...LISTING, files: [{...FILE, accounts: FILE.accounts.map(renamed)}], accounts: LISTING.accounts.map(renamed)}});
        await tick();
        const opened = screen.getByTestId("accounts-sheet");
        expect(opened.dataset.account).toBe("expenses:saas");
        await vi.waitFor(() => expect(document.activeElement).toBe(opened));
    });

    it("keeps the edits being saved from the keys", async () => {
        const api = fakeApi({saveFile: () => new Promise(() => {})});
        mount({api});
        const sheet = await openRow("assets:bank:checking");
        await fireEvent.click(within(sheet).getByRole("radio", {name: /Asset/}));
        await fireEvent.click(within(sheet).getByRole("radio", {name: /Liabilit/}));
        const preview = (): string => screen.getByTestId("accounts-sheet").textContent;
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        const before = preview();
        press("z");
        press("Backspace", IS_MAC ? {metaKey: true} : {ctrlKey: true});
        expect(preview()).toBe(before);
    });

    it("keeps the focus in the rename dialog, through its preview, and gives it back", async () => {
        let answer!: () => void;
        const api = fakeApi();
        const rename = api.rename;
        api.rename = (request) => new Promise((resolve) => (answer = () => void rename(request).then(resolve)));
        mount({api});
        const sheet = await openRow("expenses:software");
        const opener = within(sheet).getByTestId("accounts-rename-open");
        opener.focus();
        await fireEvent.click(opener);
        const dialog = screen.getByTestId("accounts-rename");
        const to = within(dialog).getByTestId("accounts-rename-to");
        expect(document.activeElement).toBe(to);
        await fireEvent.input(to, {target: {value: "expenses:saas"}});
        await fireEvent.submit(dialog);
        // Still loading: the field keeps the focus, so the next Enter renames.
        expect(document.activeElement).toBe(to);
        expect((to as HTMLInputElement).disabled).toBe(false);
        expect((to as HTMLInputElement).readOnly).toBe(true);
        await fireEvent.submit(dialog);
        answer();
        await screen.findByTestId("accounts-rename-preview");
        expect(api.calls.rename).toHaveLength(1);
        // Tab from the last button goes round to the field, not to the page.
        const last = within(dialog).getByTestId("accounts-rename-apply");
        last.focus();
        await fireEvent.keyDown(last, {key: "Tab"});
        expect(document.activeElement).toBe(to);
        await fireEvent.keyDown(document.body, {key: "Escape"});
        expect(screen.queryByTestId("accounts-rename")).toBeNull();
        expect(document.activeElement).toBe(opener);
    });

    it("shows a rename's warnings in its preview", async () => {
        const warning = "expenses:software keeps its declaration because it has alias lines under it; remove it by hand if you no longer need it.";
        const base = fakeApi();
        const api = fakeApi({
            rename: async (request) => {
                const answer = await base.rename(request);
                return answer.ok ? {ok: true, value: {...answer.value, merge: true, warnings: [warning]}} : answer;
            },
        });
        mount({api});
        const sheet = await openRow("expenses:software");
        await fireEvent.click(within(sheet).getByTestId("accounts-rename-open"));
        const dialog = screen.getByTestId("accounts-rename");
        await fireEvent.input(within(dialog).getByTestId("accounts-rename-to"), {target: {value: "expenses:saas"}});
        await fireEvent.submit(dialog);
        await tick();
        expect(screen.getByTestId("accounts-rename-warnings").textContent).toContain(warning);
    });

    it("says the file moved on a conflict, and reloads on request", async () => {
        const api = fakeApi({saveFile: () => Promise.resolve({ok: false, failure: {message: "changed on disk", conflict: true}})});
        const {cfg} = mount({api});
        const sheet = await openRow("expenses:hosting");
        await fireEvent.input(within(sheet).getByPlaceholderText("Hosting"), {target: {value: "Hosting"}});
        await fireEvent.click(within(sheet).getByTestId("accounts-save"));
        await tick();
        expect(screen.getByTestId("accounts-conflict")).toBeDefined();
        await fireEvent.click(screen.getByText("Reload and discard my changes"));
        expect(cfg.reload).toHaveBeenCalled();
    });

    it("opens a brand-new name as an undeclared account", async () => {
        mount();
        press("n");
        await tick();
        await fireEvent.input(screen.getByTestId("accounts-new-name"), {target: {value: "assets:receivable:cobalt"}});
        await fireEvent.click(screen.getByTestId("accounts-new-open"));
        const sheet = screen.getByTestId("accounts-sheet");
        expect(sheet.dataset.account).toBe("assets:receivable:cobalt");
        expect(within(sheet).getByTestId("accounts-summary").textContent).toContain("Not declared");
    });

    it("filters by tag queries and views", async () => {
        mount();
        await fireEvent.input(screen.getByTestId("accounts-filter"), {target: {value: "type:x"}});
        expect(screen.getAllByTestId("accounts-row").map((r) => r.dataset.account)).toEqual(["expenses:hosting", "expenses:software", "expenses:travel"]);
        await fireEvent.input(screen.getByTestId("accounts-filter"), {target: {value: ""}});
        press("v");
        press("v");
        expect(screen.getAllByTestId("accounts-row").map((r) => r.dataset.account)).toEqual(["habits:meditate"]);
    });

    it("shows a read-only listing without letting anything change", async () => {
        mount({listing: {...LISTING, editable: false}});
        expect(screen.getByTestId("accounts-read-only")).toBeDefined();
        const sheet = await openRow("expenses:hosting");
        expect((within(sheet).getByTestId("accounts-save") as HTMLButtonElement).disabled).toBe(true);
    });
    describe("an account declared more than once", () => {
        // Each year's file declares the same accounts (legal in hledger);
        // 2026.journal also declares one twice, and repeats a tag on one line.
        const YEAR_2025: AccountFile = {
            journalId: "2025.journal",
            label: "2025.journal",
            revision: "rev-25",
            writable: true,
            accounts: [
                {...entry(0, "assets:bank:checking", {type: "C", note: "first"}), journalId: "2025.journal", line: 1},
                {...entry(1, "expenses:food", {type: "X"}), journalId: "2025.journal", line: 2},
            ],
        };
        const YEAR_2026: AccountFile = {
            journalId: "2026.journal",
            label: "2026.journal",
            revision: "rev-26",
            writable: true,
            accounts: [
                {...entry(0, "assets:bank:checking", {type: "A", note: "second"}), journalId: "2026.journal", line: 1, repeat: true},
                {...entry(1, "expenses:food"), journalId: "2026.journal", line: 2, repeat: true},
                {
                    journalId: "2026.journal",
                    index: 2,
                    line: 3,
                    name: "expenses:food",
                    tags: [
                        {name: "mood", value: "ok"},
                        {name: "mood", value: "ok"},
                    ],
                    note: "",
                    repeat: true,
                },
            ],
        };
        const DUPLICATED: AccountListing = {
            ...LISTING,
            files: [YEAR_2025, YEAR_2026],
            accounts: [info("assets:bank:checking", {type: "C", typeSource: "own"}), info("expenses:food", {type: "X", typeSource: "own"})],
        };

        it("lists each account once, without a duplicate-key crash", () => {
            expect(() => {
                mount({listing: DUPLICATED, config: {}});
                flushSync();
            }).not.toThrow();
            const names = screen.getAllByTestId("accounts-row").map((row) => row.dataset.account);
            expect(names.filter((name) => name === "assets:bank:checking")).toHaveLength(1);
            expect(names.filter((name) => name === "expenses:food")).toHaveLength(1);
        });

        it("still renders when the listing names an account twice in one file and repeats a tag", () => {
            const odd: AccountListing = {
                ...DUPLICATED,
                files: [{...YEAR_2026, accounts: YEAR_2026.accounts.filter((a) => a.index !== 1).map((a) => ({...a, repeat: false}))}],
            };
            expect(() => {
                mount({listing: odd});
                flushSync();
            }).not.toThrow();
        });

        it("edits the first declaration and names the others", async () => {
            const {api} = mount({listing: DUPLICATED});
            const sheet = await openRow("assets:bank:checking");
            expect(within(sheet).getByTestId("accounts-repeated").textContent).toContain("2026.journal:1");
            await fireEvent.click(within(sheet).getByTestId("accounts-tab-money"));
            await fireEvent.click(within(sheet).getByTestId("accounts-clearing-box"));
            await fireEvent.click(within(sheet).getByTestId("accounts-save"));
            await tick();
            expect(api.calls.saveFile).toHaveLength(1);
            expect(api.calls.saveFile[0]).toMatchObject({journalId: "2025.journal", body: {revision: "rev-25", edits: [{kind: "replace", index: 0}]}});
        });
    });
});
