// Mounting the QuickBooks Journal import panel directly — the unmapped-account
// resolution flow and the commit flow.
//
// The store is real (`qbJournalStore`, driven through a stubbed `fetch`), for
// the reason `AliasPanel.svelte.test.ts` gives for the same choice: a mocked
// store would prove the panel renders whatever it is handed, and what
// actually breaks in a screen like this is what it does with a real response
// — a mapping save that does not reuse the alias wire correctly, a commit
// whose 400 refusal never reaches the screen, a re-sort offered for a file
// that already sorted.
//
// EVERY test uses its own `stageId`. `qbJournalStore` is a module singleton
// shared by every test in this FILE, and `ensurePreview` fetches once per
// stage by design (`qbJournalStore.test.ts`'s own coverage) — a shared id
// across tests would have the second test silently reading the first test's
// cached preview instead of the response its own fetch stub describes.

import {settings} from "#lib/stores/settings.svelte.js";
import {bookEngine, bookUnmapped} from "#lib/testing/bookFixture.js";
import {connectFakeEngine, FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {goto} from "$app/navigation";
import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
import {wireRow} from "#lib/testing/journalViewFixture.js";
import {qbStagedTxnWire, txnFixture} from "#lib/testing/reviewFixture.js";
import ChangeGuard from "#lib/reconcile/ui/ChangeGuard.svelte";
import QbJournalPanel from "./QbJournalPanel.svelte";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));

const json = (body: unknown): Response => new Response(JSON.stringify(body), {status: 200, headers: {"Content-Type": "application/json"}});

type FetchCall = [string, RequestInit | undefined];

/** One unmapped-account preview, for `stageId`. */
function previewUnmapped(stageId: string): Record<string, unknown> {
    return {
        stageId,
        transactionCount: 2,
        postingCount: 4,
        dateFormat: {format: "%m/%d/%Y", ambiguous: false},
        unmappedAccounts: ["3000 Member Equity"],
        sample: [{id: "441", date: "2026-01-05", description: "Deposit", postings: ["assets:bank:checking  1000.00", "3000 Member Equity  -1000.00"]}],
        idMatches: null,
        sources: [bookUnmapped("3000 Member Equity")],
    };
}

/** The same preview once every account has an alias, so a commit may run. */
function previewMapped(stageId: string): Record<string, unknown> {
    return {
        ...previewUnmapped(stageId),
        unmappedAccounts: [],
        sources: [],
        idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
    };
}

afterEach(() => vi.unstubAllGlobals());

describe("COMPONENT QbJournalPanel — the export instructions", () => {
    it("tells the user where the export comes from and that re-downloading is safe", async () => {
        await connectFakeEngine({"/api/import/qb-journal/help-1/preview": previewUnmapped("help-1")});

        render(QbJournalPanel, {props: {stageId: "help-1", accountNames: []}});

        await vi.waitFor(() => expect(screen.getByTestId("qb-export-help")).toBeTruthy());
        const help = screen.getByTestId("qb-export-help").textContent ?? "";
        expect(help).toMatch(/Reports.*Journal/);
        expect(help).toMatch(/Export to Excel/);
        expect(help).toMatch(/safe/i);
    });
});

describe("COMPONENT QbJournalPanel — QuickBooks accounts nothing maps", () => {
    it("lists every one and keeps the Import button disabled while any remain", async () => {
        await connectFakeEngine({"/api/import/qb-journal/unmapped-1/preview": previewUnmapped("unmapped-1")});

        render(QbJournalPanel, {props: {stageId: "unmapped-1", accountNames: []}});

        await vi.waitFor(() => expect(screen.getByTestId("qb-unmapped")).toBeTruthy());
        expect(screen.getByTestId("qb-unmapped").textContent).toContain("3000 Member Equity");
        expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(true);
        expect(screen.getByText("1 name needs an account first.")).toBeDefined();
    });

    it("holds a typed account until Import, which writes it with everything else", async () => {
        const stageId = "unmapped-2";
        const engine = bookEngine(
            {
                preview: {...previewUnmapped(stageId), problems: [], problemCount: 0},
                commit: {
                    imported: 2,
                    updated: 0,
                    idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
                    ordering: {inOrder: true, files: []},
                },
            },
            {"/version": "1.52"}
        );
        vi.stubGlobal("fetch", engine.fetch);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("book-account")).toBeTruthy());

        await fireEvent.click(screen.getByTestId("book-account"));
        const input = screen.getByRole("combobox", {name: "Account for 3000 Member Equity"}) as HTMLInputElement;
        await fireEvent.input(input, {target: {value: "equity:opening"}});
        await fireEvent.keyDown(input, {key: "Escape"});
        await fireEvent.keyDown(input, {key: "Enter"});
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));
        // Nothing but previews so far: no alias, no declaration.
        expect(engine.asked.filter(({method}) => method !== "GET").every(({path}) => path.endsWith("/preview"))).toBe(true);

        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        const commit = engine.asked.find(({path}) => path.endsWith("/commit"));
        expect(commit?.body).toEqual({stageId, mode: "rename", mapping: {"3000 Member Equity": {account: "equity:opening"}}});
    });
});

describe("COMPONENT QbJournalPanel — the commit flow", () => {
    it("shows the imported count once the write succeeds", async () => {
        const stageId = "commit-1";
        const idMatches = {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0};
        const commit = {imported: 2, updated: 0, idMatches, ordering: {inOrder: true, files: []}};
        await connectFakeEngine({
            [`/api/import/qb-journal/${stageId}/preview`]: {...previewMapped(stageId), idMatches},
            "/api/import/qb-journal/commit": commit,
        });

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));

        await fireEvent.click(screen.getByTestId("qb-commit"));

        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        expect(screen.getByTestId("qb-imported").textContent).toContain("2 transactions");
        expect(screen.queryByTestId("qb-out-of-order")).toBeNull();
    });

    it("offers a re-sort when the write leaves a file out of order, and reports how many moved once pressed", async () => {
        const stageId = "commit-2";
        const idMatches = {new: 1, unchanged: 0, conflicting: [], conflictingTotal: 0};
        const commitOutOfOrder = {
            imported: 1,
            updated: 0,
            idMatches,
            ordering: {
                inOrder: false,
                files: [{journalId: "main.journal", inOrder: false, moves: [{date: "2020-01-01", description: "Old entry", fromLine: 40, toLine: 4}]}],
            },
        };
        const fetchMock = vi.fn((url: string) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            if (url.endsWith("/qb-journal/commit")) return Promise.resolve(json(commitOutOfOrder));
            if (url.endsWith("/api/import/sort")) return Promise.resolve(json({moved: 1}));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        vi.stubGlobal("fetch", fetchMock);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));

        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(screen.getByTestId("qb-out-of-order")).toBeTruthy());
        expect(screen.getByText(/main\.journal is no longer in date order/)).toBeDefined();

        await fireEvent.click(screen.getByTestId("qb-sort"));

        await vi.waitFor(() => expect(screen.getByTestId("qb-sorted")).toBeTruthy());
        expect(screen.getByTestId("qb-sorted").textContent).toContain("1 transaction");
        expect(screen.queryByTestId("qb-out-of-order")).toBeNull();
    });

    it("shows the server's 400 refusal naming every unmapped account rather than crashing", async () => {
        const stageId = "commit-3";
        const refusal = "these QuickBooks accounts have no matching alias, so nothing was written: 3000 Member Equity";
        const idMatches = {new: 0, unchanged: 0, conflicting: [], conflictingTotal: 0};
        const fetchMock = vi.fn((url: string) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            if (url.endsWith("/qb-journal/commit")) return Promise.resolve(new Response(refusal, {status: 400}));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        vi.stubGlobal("fetch", fetchMock);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));

        await fireEvent.click(screen.getByTestId("qb-commit"));

        await vi.waitFor(() => expect(screen.getByTestId("qb-commit-error")).toBeTruthy());
        expect(screen.getByTestId("qb-commit-error").textContent).toContain("3000 Member Equity");
    });

    it("asks before it changes a reconciled period, and keeps the answers when told not to", async () => {
        const stageId = "commit-reconciled";
        const question =
            "This changes entries in a period you have already reconciled: checking through Jan 12, 2026, and it won't match its statement until you have put it right.";
        const idMatches = {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0};
        const bodies: {intoReconciled?: boolean}[] = [];
        vi.stubGlobal("fetch", (url: string, init?: RequestInit) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            if (!url.endsWith("/qb-journal/commit")) return Promise.resolve(new Response("no route", {status: 404}));
            const body = JSON.parse(String(init?.body)) as {intoReconciled?: boolean};
            bodies.push(body);
            const written = {imported: 2, updated: 0, idMatches, ordering: {inOrder: true, files: []}};
            return Promise.resolve(body.intoReconciled === true ? json(written) : new Response(question, {status: 422}));
        });
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
        render(ChangeGuard);
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect((screen.getByTestId("qb-commit") as HTMLButtonElement).disabled).toBe(false));

        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(screen.getByTestId("reconciled-guard").textContent).toContain(question));
        await fireEvent.click(screen.getByTestId("guard-cancel"));
        await vi.waitFor(() =>
            expect(screen.getByTestId("qb-commit-error").textContent).toMatch(/^\s*Nothing was imported\.\s+Your answers are still here\.\s*$/)
        );
        expect(bodies.map((body) => body.intoReconciled)).toEqual([undefined]);

        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(screen.getByTestId("reconciled-guard")).toBeTruthy());
        await fireEvent.click(screen.getByText("Import them anyway"));
        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        expect(bodies.map((body) => body.intoReconciled)).toEqual([undefined, undefined, true]);
    });
    it("lists each differing row and replaces only the rows chosen to take the export's version", async () => {
        const stageId = "commit-update";
        const idMatches = {
            new: 0,
            unchanged: 0,
            conflicting: [
                {
                    id: "7720",
                    index: 5,
                    date: "2025-11-17",
                    description: "Ridgeline Partners, LP",
                    updatable: true,
                    diffs: [{field: "posting 1 amount", existing: "$70000.00", incoming: "$74999.71"}],
                },
                {
                    id: "7721",
                    index: 6,
                    date: "2026-01-06",
                    description: "Card charge",
                    updatable: false,
                    diffs: [{field: "status", existing: "*", incoming: ""}],
                },
            ],
            conflictingTotal: 2,
        };
        const commit = {imported: 0, updated: 1, updatedIds: ["7720"], idMatches, ordering: {inOrder: true, files: []}};
        const fetchMock = vi.fn((url: string) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            if (url.endsWith("/qb-journal/commit")) return Promise.resolve(json(commit));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        vi.stubGlobal("fetch", fetchMock);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getAllByTestId("conflict-row").map((row) => row.dataset.id)).toEqual(["7720", "7721"]));
        const [first, second] = screen.getAllByTestId("conflict-row") as HTMLElement[];
        if (first === undefined || second === undefined) throw new Error("two rows");

        // Field | In your journal | In the export, with what differs marked.
        expect(first.textContent).toContain("Ridgeline Partners, LP");
        expect(first.textContent).toContain("Nov 17, 2025");
        expect(within(first).getByText("Posting 1 amount")).toBeTruthy();
        expect(within(first).getByTestId("conflict-existing").querySelector("mark")?.textContent).toBe("$70000.00");
        expect(within(first).getByTestId("conflict-incoming").querySelector("mark")?.textContent).toBe("$74999.71");

        // Keep mine is every row's default; a row an update would not change offers no choice, and says why.
        expect((within(first).getByTestId("conflict-keep") as HTMLInputElement).checked).toBe(true);
        expect((within(second).getByTestId("conflict-use") as HTMLInputElement).disabled).toBe(true);
        expect(within(second).getByTestId("conflict-not-updatable").textContent).toMatch(/status/);

        await fireEvent.click(within(first).getByTestId("conflict-use"));
        expect(screen.getByTestId("conflict-choice-summary").textContent).toMatch(/replaces 1 with the export's version and keeps yours for 1/);
        await fireEvent.click(screen.getByTestId("qb-commit"));

        await vi.waitFor(() => expect(screen.getByTestId("qb-updated")).toBeTruthy());
        const sent = (fetchMock.mock.calls as unknown as FetchCall[]).find(([url]) => url.endsWith("/qb-journal/commit"));
        expect(JSON.parse((sent?.[1] as RequestInit).body as string)).toEqual({stageId, mode: "rename", updateIds: ["7720"]});
        expect(screen.getByTestId("qb-updated").textContent).toContain("Updated 1 changed transaction");
        expect(screen.getByTestId("qb-updated").textContent).toContain("7720");
    });

    it("opens a differing row in the journal only while its index still names that row", async () => {
        const stageId = "conflict-open";
        const idMatches = {
            new: 0,
            unchanged: 0,
            conflicting: [
                {
                    id: "7730",
                    index: 8,
                    date: "2026-02-02",
                    description: "Moved",
                    updatable: true,
                    diffs: [{field: "date", existing: "2026-02-02", incoming: "2026-02-03"}],
                },
                {
                    id: "7731",
                    index: 9,
                    date: "2026-02-03",
                    description: "Still here",
                    updatable: true,
                    diffs: [{field: "date", existing: "2026-02-03", incoming: "2026-02-04"}],
                },
            ],
            conflictingTotal: 2,
        };
        const holding = (index: number, id: string): Response => json(wireRow({...txnFixture(index, "Held"), tags: [["id", id]]}));
        const fetchMock = vi.fn((url: string) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            // Index 8 now holds some other row; index 9 still holds 7731.
            if (url.includes("/api/transactions/8")) return Promise.resolve(holding(8, "9999"));
            if (url.includes("/api/transactions/9")) return Promise.resolve(holding(9, "7731"));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        vi.stubGlobal("fetch", fetchMock);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        // Waits for THIS stage's rows: the store is shared by every test here.
        await vi.waitFor(() => expect(screen.getAllByTestId("conflict-row").map((row) => row.dataset.id)).toEqual(["7730", "7731"]));
        const [moved, held] = screen.getAllByTestId("conflict-row") as HTMLElement[];
        if (moved === undefined || held === undefined) throw new Error("two rows");
        const previewReads = (): number =>
            (fetchMock.mock.calls as unknown as FetchCall[]).filter(([url]) => url.endsWith(`/qb-journal/${stageId}/preview`)).length;
        const before = previewReads();

        await fireEvent.click(within(moved).getByTestId("conflict-open"));
        await vi.waitFor(() => expect(within(moved).getByTestId("conflict-notice").textContent).toMatch(/changed since/));
        expect(txnModal.open).toBe(false);
        // The list is read again.
        await vi.waitFor(() => expect(previewReads()).toBe(before + 1));

        await fireEvent.click(within(held).getByTestId("conflict-open"));
        await vi.waitFor(() => expect(txnModal.targetIndex).toBe(9));
        expect(vi.mocked(goto)).toHaveBeenCalled();
        txnModal.close();
    });

    it("shows both whole transactions on request", async () => {
        const stageId = "conflict-whole";
        const idMatches = {
            new: 0,
            unchanged: 0,
            conflicting: [
                {
                    id: "7740",
                    index: 11,
                    date: "2026-03-01",
                    description: "Deposit",
                    updatable: true,
                    diffs: [{field: "description", existing: "Deposit", incoming: "Deposit 2"}],
                },
            ],
            conflictingTotal: 1,
        };
        const fetchMock = vi.fn((url: string) => {
            if (url.endsWith("/version")) return Promise.resolve(json("1.52"));
            if (url.endsWith(`/qb-journal/${stageId}/preview`)) return Promise.resolve(json({...previewMapped(stageId), idMatches}));
            if (url.endsWith(`/qb-journal/${stageId}/entries`))
                return Promise.resolve(json({total: 1, entries: [qbStagedTxnWire(txnFixture(1, "Deposit 2"), "7740", {classification: "changed"})]}));
            if (url.includes("/api/transactions/11")) return Promise.resolve(json(wireRow({...txnFixture(11, "Deposit"), tags: [["id", "7740"]]})));
            return Promise.resolve(new Response("no route", {status: 404}));
        });
        vi.stubGlobal("fetch", fetchMock);
        if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getAllByTestId("conflict-row").map((row) => row.dataset.id)).toEqual(["7740"]));
        expect(screen.queryByTestId("conflict-whole")).toBeNull();
        await fireEvent.click(screen.getByTestId("conflict-show-whole"));
        await vi.waitFor(() => expect(within(screen.getByTestId("conflict-whole")).getAllByTestId("detail-description")[0]?.textContent).toContain("Deposit"));
        await vi.waitFor(() => expect(screen.getByTestId("conflict-incoming-txn").textContent).toContain("Deposit 2"));
    });
});

describe("COMPONENT QbJournalPanel — reconciled entries", () => {
    it("says what the file has reconciled, before Import and in the result, even when no entry is new", async () => {
        const stageId = "reconciled-1";
        const message = "Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. Does that match your last statement?";
        const marks = {reconciled: [{account: "assets:checking", message}], reconciledNotes: []};
        const idMatches = {new: 0, unchanged: 2, conflicting: [], conflictingTotal: 0};
        await connectFakeEngine({
            "/api/import/qb-journal/commit": {imported: 0, updated: 0, idMatches, ordering: {inOrder: true, files: []}, ...marks},
            [`/api/import/qb-journal/${stageId}/preview`]: {...previewMapped(stageId), idMatches, ...marks},
        });

        render(QbJournalPanel, {props: {stageId, accountNames: []}});

        await vi.waitFor(() => expect(screen.getByTestId("qb-reconciled").textContent).toBe(message));
        const button = screen.getByTestId<HTMLButtonElement>("qb-commit");
        expect(button.disabled).toBe(false);
        await fireEvent.click(button);
        // The question was asked before the import. The result keeps only the fact.
        const kept = message.replace(" Does that match your last statement?", "");
        await vi.waitFor(() => expect(within(screen.getByTestId("qb-result")).getByTestId("qb-reconciled").textContent).toBe(kept));
    });

    it("names the cash and the shares of one account, before Import and in the result", async () => {
        const stageId = "reconciled-shares";
        const messages = ["Broker: this adds entries of cash.", "Broker: this adds entries of shares."];
        const marks = {reconciled: messages.map((message) => ({account: "assets:broker", message})), reconciledNotes: []};
        const idMatches = {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0};
        await connectFakeEngine({
            "/api/import/qb-journal/commit": {imported: 2, updated: 0, idMatches, ordering: {inOrder: true, files: []}, ...marks},
            [`/api/import/qb-journal/${stageId}/preview`]: {...previewMapped(stageId), idMatches, ...marks},
        });
        const said = (entries: readonly HTMLElement[]) => entries.map((entry) => entry.textContent);

        render(QbJournalPanel, {props: {stageId, accountNames: []}});

        await vi.waitFor(() => expect(said(screen.getAllByTestId("qb-reconciled"))).toEqual(messages));
        await fireEvent.click(screen.getByTestId("qb-commit"));
        await vi.waitFor(() => expect(said(within(screen.getByTestId("qb-result")).getAllByTestId("qb-reconciled"))).toEqual(messages));
    });

    it("says why nothing can be imported before the write is tried", async () => {
        const stageId = "refused-1";
        const refused = "Your journal says assets:checking holds $1000.00 on Mar 31, 2026.";
        await connectFakeEngine({[`/api/import/qb-journal/${stageId}/preview`]: {...previewMapped(stageId), refused}});

        render(QbJournalPanel, {props: {stageId, accountNames: []}});

        await vi.waitFor(() => expect(screen.getByTestId("imports-refused").textContent).toBe(`This can't be imported as it is. ${refused}`));
    });
});

describe("COMPONENT QbJournalPanel — records that can't be read", () => {
    const problem = (line: number): Record<string, unknown> => ({
        id: `p-${line}`,
        fix: "date",
        amount: "-41.10",
        reconciled: false,
        line,
        account: "Checking",
        text: "T-41.10\nPHardware",
        reason: "no date",
    });

    it("lists them before Import, which stays open, and again in the result", async () => {
        const stageId = "problems-1";
        const listed = {problemCount: 2, problems: [problem(11), {...problem(48), account: null}]};
        await connectFakeEngine({
            "/api/import/qb-journal/commit": {
                imported: 2,
                updated: 0,
                idMatches: {new: 2, unchanged: 0, conflicting: [], conflictingTotal: 0},
                ordering: {inOrder: true, files: []},
                ...listed,
            },
            [`/api/import/qb-journal/${stageId}/preview`]: {...previewMapped(stageId), ...listed},
        });

        render(QbJournalPanel, {props: {stageId, accountNames: []}});

        await vi.waitFor(() => expect(screen.getAllByTestId("qb-problem")).toHaveLength(2));
        expect(screen.getByRole("heading", {name: "2 records can't be read"})).toBeDefined();
        const [first, second] = screen.getAllByTestId("qb-problem").map((item) => item.textContent ?? "");
        expect(first).toContain("Line 11, Checking: no date");
        expect(second).toContain("Line 48: no date");
        const button = screen.getByTestId("qb-commit") as HTMLButtonElement;
        expect(button.disabled).toBe(false);

        await fireEvent.click(button);
        await vi.waitFor(() => expect(within(screen.getByTestId("qb-result")).getAllByTestId("qb-problem")).toHaveLength(2));
        expect(within(screen.getByTestId("qb-result")).getByText("2 records left out, because they can't be read")).toBeDefined();
    });

    it("says how many it doesn't list, and offers them", async () => {
        const stageId = "problems-2";
        await connectFakeEngine({
            [`/api/import/qb-journal/${stageId}/preview`]: {
                ...previewMapped(stageId),
                problemCount: 250,
                problems: Array.from({length: 200}, (_, i) => problem(i + 1)),
            },
        });

        render(QbJournalPanel, {props: {stageId, accountNames: []}});

        await vi.waitFor(() => expect(screen.getByRole("heading", {name: "250 records can't be read"})).toBeDefined());
        expect(screen.getByTestId("book-more-problems").textContent).toContain("50 left");
    });

    it("says nothing when every record was read", async () => {
        const stageId = "problems-3";
        await connectFakeEngine({[`/api/import/qb-journal/${stageId}/preview`]: previewUnmapped(stageId)});
        render(QbJournalPanel, {props: {stageId, accountNames: []}});
        await vi.waitFor(() => expect(screen.getByTestId("qb-unmapped")).toBeTruthy());
        expect(screen.queryByTestId("qb-problems")).toBeNull();
    });
});

// Last in the file: the store is shared, and a test after this one would
// briefly see the QIF preview before its own arrives.
describe("COMPONENT QbJournalPanel — a QIF export", () => {
    it("speaks of QIF, not QuickBooks, anywhere on the screen", async () => {
        await connectFakeEngine({
            "/api/import/qb-journal/qif-1/preview": {
                ...previewUnmapped("qif-1"),
                source: "qif",
                sourceLabel: "QIF",
                unmappedAccounts: ["Food:Groceries"],
                sources: [bookUnmapped("Food:Groceries")],
            },
        });

        render(QbJournalPanel, {props: {stageId: "qif-1", format: "qif", accountNames: []}});

        // Waits for THIS stage's preview: the store is shared by every test here.
        await vi.waitFor(() => expect(screen.getByTestId("book-row").dataset.name).toBe("Food:Groceries"));
        expect(screen.getByRole("heading", {name: "QIF export"})).toBeDefined();
        const help = screen.getByTestId("qb-export-help").textContent ?? "";
        expect(help).toMatch(/QIF/);
        expect(help).not.toMatch(/QuickBooks/);
        expect(screen.queryByText(/QuickBooks/)).toBeNull();
    });
});
