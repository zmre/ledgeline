// Journal detail mode at the level jsdom can see: which rows a
// transaction draws in each rows mode, what a header line and a posting line
// hold, Debit and Credit, banding, and the `d`, `l`, `L`, `e` and `c` keys.
//
// The entries have the shapes of fixtures/journal-view/long-entries.journal
// (payroll with an elided net pay, revenue recognition with a repeated
// account) plus the Corner Grocer entry (code, date2, a pending leg) and a
// two-line one-flow purchase that auto mode keeps on one line. The fake
// engine serves `/api/journal/layout` from the same rows, as the real one does.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {Amount, AmountStyle, ISODate, Posting, Transaction} from "#lib/domain/types.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import {summaryBody, VIEW_GENERATION, wireRow} from "#lib/testing/journalViewFixture.js";
import {txnModal} from "./edit/modalState.svelte";
import {quickEdit} from "./quickEdit.svelte";
import TransactionTable from "./TransactionTable.svelte";

const DOLLARS: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const SHARES: AmountStyle = {side: "R", spaced: true, precision: 0, decimalPoint: ".", digitGroups: null};
const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style: DOLLARS});

const posting = (account: string, amounts: Amount[], extra: Partial<Posting> = {}): Posting => ({
    account,
    amounts,
    status: "unmarked",
    comment: "",
    tags: [],
    ...extra,
});

const txn = (index: number, date: ISODate, description: string, postings: Posting[], extra: Partial<Transaction> = {}): Transaction => ({
    index,
    date,
    status: "unmarked",
    description,
    code: "",
    comment: "",
    tags: [],
    postings,
    ...extra,
});

const PAYROLL = txn(
    5,
    "2026-02-27",
    "Payroll run",
    [
        posting("expenses:payroll:salaries", [usd(4_250_000)], {comment: "Gross wages"}),
        posting("expenses:payroll:employer-taxes", [usd(325_125)], {comment: "Employer FICA"}),
        posting("expenses:payroll:benefits", [usd(418_000)], {comment: "Health and dental"}),
        posting("expenses:payroll:processing-fees", [usd(21_500)]),
        posting("liabilities:payroll:withholding", [usd(-986_240)], {comment: "Employee taxes withheld"}),
        posting("liabilities:payroll:benefits", [usd(-104_500)], {comment: "Employee benefit share"}),
        posting("assets:bank:operating", [usd(-3_923_885)], {elided: true}),
    ],
    {comment: "ref: PR-0204", tags: [["ref", "PR-0204"]]}
);

const COFFEE = txn(4, "2026-02-20", "Coffee", [posting("expenses:food:coffee", [usd(500)]), posting("assets:bank:checking", [usd(-500)])]);

const RECOGNITION = txn(
    3,
    "2026-01-31",
    "Month-end: revenue recognition",
    [
        posting("liabilities:unearned-revenue", [usd(1_240_000)], {comment: "Northwind annual plan"}),
        posting("revenue:subscriptions", [usd(-1_240_000)], {comment: "Northwind annual plan"}),
        posting("liabilities:unearned-revenue", [usd(625_000)], {comment: "Contoso support"}),
        posting("revenue:support", [usd(-625_000)], {comment: "Contoso support"}),
        posting("liabilities:unearned-revenue", [usd(-3_000_000)], {comment: "New annual billings"}),
        posting("assets:accounts-receivable", [usd(1_135_000)], {elided: true}),
    ],
    {comment: "ref: JE-0412", tags: [["ref", "JE-0412"]]}
);

const GROCER = txn(
    2,
    "2026-01-03",
    "Corner Grocer | weekly shop",
    [
        posting("expenses:food:groceries", [usd(8412)], {comment: "organic produce"}),
        posting("expenses:household", [usd(1588)]),
        posting("assets:bank:checking", [usd(-10_000)], {status: "pending", elided: true}),
    ],
    {status: "cleared", code: "1042", date2: "2026-01-05"}
);

/** Every odd case on one entry: two commodities on one leg, a virtual leg, a generated leg and a leg with its own date and status. */
const MIXED = txn(1, "2026-01-02", "Broker sweep", [
    posting("assets:broker", [{commodity: "VTI", qty: dec(10, 0), style: SHARES}, usd(-50_000)]),
    posting("budget:food", [usd(2000)], {type: "virtual"}),
    posting("liabilities:tax", [usd(100)], {generated: {rule: 0, query: "expenses:food"}}),
    posting("assets:cash", [usd(-2100)], {status: "cleared", date: "2026-01-04"}),
]);

/** Newest first, with the `compact` flag the engine would serve. */
const TXNS: readonly {txn: Transaction; compact: boolean}[] = [
    {txn: PAYROLL, compact: false},
    {txn: COFFEE, compact: true},
    {txn: RECOGNITION, compact: false},
    {txn: GROCER, compact: false},
    {txn: MIXED, compact: false},
];

/** The engine's row count: max(1, amounts) per posting. */
const linesOf = (t: Transaction): number => t.postings.reduce((sum, p) => sum + Math.max(1, p.amounts.length), 0);

/** Run-length encoded `[lines, compact, count]`, as `/api/journal/layout` serves it. `shrink` takes rows off one position's count (a layout from before an edit). */
function layoutRuns(shrink: {position: number; by: number} | null): [number, boolean, number][] {
    const runs: [number, boolean, number][] = [];
    TXNS.forEach(({txn: t, compact}, position) => {
        const lines = linesOf(t) - (shrink?.position === position ? shrink.by : 0);
        const last = runs[runs.length - 1];
        if (last !== undefined && last[0] === lines && last[1] === compact) last[2] += 1;
        else runs.push([lines, compact, 1]);
    });
    return runs;
}

let layoutRequests = 0;
let shrink: {position: number; by: number} | null = null;

async function show(): Promise<void> {
    await connectFakeEngine();
    layoutRequests = 0;
    const rows = TXNS.map(({txn: t, compact}) => ({...wireRow(t), compact}));
    vi.stubGlobal("fetch", (input: RequestInfo | URL) => {
        const url = new URL(String(input));
        const json = (body: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(body), {status}));
        const path = url.pathname;
        if (path.endsWith("/api/transactions")) return Promise.resolve(new Response("", {status: 405}));
        if (path.endsWith("/api/journal")) return json(FAKE_JOURNAL_INFO);
        if (path.endsWith("/api/diagnostics")) return json({count: 0, maxSeverity: null, diagnostics: []});
        if (path.endsWith("/api/journal/rows")) return json({generation: VIEW_GENERATION, total: rows.length, offset: 0, rows});
        if (path.endsWith("/api/journal/summary")) return json(summaryBody(rows.length));
        if (path.endsWith("/api/journal/layout")) {
            layoutRequests += 1;
            return json({generation: VIEW_GENERATION, total: rows.length, runs: layoutRuns(shrink)});
        }
        if (path.endsWith("/api/matches")) return json({proposals: [], older: 0, clearing: true});
        return Promise.resolve(new Response(`no route for ${url}`, {status: 404}));
    });
    await editing.probe();
    await journal.refresh({force: true});
    resetJournalView();
    journalView.sync(FAKE_ENGINE, VIEW_GENERATION, {from: null, to: null, accounts: new Set(), query: ""});
    await vi.waitFor(() => {
        if (journalView.total === null || journalView.rowAt(0) === null) throw new Error(`not loaded: ${journalView.error}`);
    });
}

/** Mount the table and wait for the layout it asks for (auto and detail) to be drawn by. */
async function mount(): Promise<void> {
    render(TransactionTable);
    await tick();
    if (journalView.wantLayout) await vi.waitFor(() => expect(journalView.layout).not.toBeNull());
    await tick();
}

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

/** The header (or one-line) row of transaction `index`. */
const rowOf = (index: number): HTMLElement => document.querySelector(`tbody tr[data-txn='${index}']`) as HTMLElement;
/** The posting-line rows drawn under transaction `index`'s row, up to the next transaction. */
function linesUnder(index: number): HTMLElement[] {
    const out: HTMLElement[] = [];
    for (let next = rowOf(index).nextElementSibling; next !== null && !next.hasAttribute("data-txn"); next = next.nextElementSibling) {
        if (next.getAttribute("data-testid") === "posting-line") out.push(next as HTMLElement);
    }
    return out;
}
const text = (element: Element | null | undefined): string => (element?.textContent ?? "").replace(/\s+/g, " ").trim();
const notice = (): string => text(screen.getByTestId("journal-notice"));

let before: {rows: typeof settings.journalRows; detail: boolean; amounts: typeof settings.journalAmounts; columns: typeof settings.columns};

beforeEach(() => {
    before = {rows: settings.journalRows, detail: settings.journalDetail, amounts: settings.journalAmounts, columns: settings.columns};
    settings.journalRows = "auto";
    settings.journalDetail = false;
    settings.journalAmounts = "signed";
    shrink = null;
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
});

afterEach(() => {
    settings.journalRows = before.rows;
    settings.journalDetail = before.detail;
    settings.journalAmounts = before.amounts;
    settings.columns = before.columns;
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    keymap.reset();
    quickEdit.reset();
    resetJournalView();
});

describe("COMPONENT TransactionTable rows modes", () => {
    it("auto: a simple flow stays one line, everything else is a header plus a line per posting amount", async () => {
        await show();
        await mount();

        expect(layoutRequests).toBe(1);
        expect(rowOf(COFFEE.index).hasAttribute("data-expanded")).toBe(false);
        expect(linesUnder(COFFEE.index)).toHaveLength(0);
        expect(text(rowOf(COFFEE.index))).toContain("$5.00");

        expect(rowOf(PAYROLL.index).hasAttribute("data-expanded")).toBe(true);
        expect(linesUnder(PAYROLL.index)).toHaveLength(7);
        // Two commodities on one leg take two rows.
        expect(linesUnder(MIXED.index)).toHaveLength(5);
        // Only headers and one-line rows are transactions: posting lines carry no tindex.
        expect(document.querySelectorAll("tbody tr[data-txn]")).toHaveLength(TXNS.length);
    });

    it("compact: every transaction is one line, and no layout is fetched", async () => {
        settings.journalRows = "compact";
        await show();
        await mount();

        expect(layoutRequests).toBe(0);
        expect(screen.queryAllByTestId("posting-line")).toHaveLength(0);
        expect(document.querySelector("[data-expanded]")).toBeNull();
    });

    it("detail (`d`): the simple flow shows its postings too, and the live region says so", async () => {
        await show();
        await mount();

        await press("d");
        await tick();

        expect(settings.journalDetail).toBe(true);
        expect(linesUnder(COFFEE.index)).toHaveLength(2);
        expect(notice()).toBe("Showing every posting");

        await press("d");
        expect(settings.journalDetail).toBe(false);
        expect(linesUnder(COFFEE.index)).toHaveLength(0);
        expect(notice()).toBe("Showing postings for split transactions only");
    });

    it("a header line: code before the description, =date2 under Accounts, no amount", async () => {
        await show();
        await mount();

        const header = rowOf(GROCER.index);
        expect(within(header).getByTestId("txn-code").textContent).toBe("(1042)");
        expect(text(within(header).getByTestId("header-facts"))).toContain("=2026-01-05");
        expect(text(header)).not.toContain("$100.00");
        expect(header.querySelector("[data-testid='auto-badge']")).toBeNull();
    });

    it("posting lines: note, account with its full path, own status and date, signed amounts never red, elided italic", async () => {
        await show();
        await mount();

        const [wages, , , fees, withheld, , net] = linesUnder(PAYROLL.index);
        expect(text(within(wages).getByTestId("posting-note"))).toBe("Gross wages");
        expect(within(fees).queryByTestId("posting-note")).toBeNull();
        expect(within(wages).getByTitle("expenses:payroll:salaries")).toBeDefined();
        expect(text(within(withheld).getByTestId("posting-amount"))).toBe("$-9,862.40");
        expect(within(withheld).getByTestId("posting-amount").innerHTML).not.toContain("text-error");
        const inferred = within(net).getByTestId("posting-amount").querySelector("[data-elided]") as HTMLElement;
        expect(text(inferred)).toBe("$-39,238.85");
        expect(inferred.className).toContain("italic");
        expect(inferred.getAttribute("title")).toContain("Not written in the file");

        // The pending leg's own `!`; the transaction's `*` stays on the header.
        const checking = linesUnder(GROCER.index)[2];
        expect(within(checking).getByTestId("posting-status").textContent).toContain("!");
        // A leg with its own date shows it.
        const cash = linesUnder(MIXED.index)[4];
        expect(text(within(cash).getByTestId("posting-date"))).toBe("2026-01-04");
    });

    it("virtual brackets, generated postings in italic with the auto badge, and a second commodity on its own row", async () => {
        await show();
        await mount();

        const [broker, brokerCash, budget, tax] = linesUnder(MIXED.index);
        expect(text(within(broker).getByTestId("posting-amount"))).toBe("10 VTI");
        expect(text(within(brokerCash).getByTestId("posting-amount"))).toBe("$-500.00");
        expect(within(brokerCash).queryByTestId("posting-account")).toBeNull();
        expect(text(within(budget).getByTestId("posting-account"))).toBe("(budget:food)");
        expect(within(tax).getByTestId("posting-auto").getAttribute("title")).toContain("= expenses:food");
        expect(within(tax).getByTitle("liabilities:tax").className).toContain("italic");
    });

    it("Debit and Credit: two columns, positive is Debit, negative is Credit unsigned, every transaction expanded", async () => {
        settings.journalAmounts = "debitCredit";
        await show();
        await mount();

        expect(screen.getByRole("columnheader", {name: "Debit"})).toBeDefined();
        expect(screen.getByRole("columnheader", {name: "Credit"})).toBeDefined();
        expect(screen.queryByRole("columnheader", {name: "Amount"})).toBeNull();
        const [food, checking] = linesUnder(COFFEE.index);
        expect(text(within(food).getByTestId("posting-debit"))).toBe("$5.00");
        expect(text(within(food).getByTestId("posting-credit"))).toBe("");
        expect(text(within(checking).getByTestId("posting-credit"))).toBe("$5.00");
    });

    it("bands alternate transactions in auto mode, and not in compact", async () => {
        await show();
        await mount();

        expect(rowOf(COFFEE.index).className).toContain("bg-base-200/70");
        expect(rowOf(PAYROLL.index).className).not.toContain("bg-base-200/70");
        expect(linesUnder(RECOGNITION.index)[0].className).not.toContain("bg-base-200/70");
        expect(linesUnder(GROCER.index)[0].className).toContain("bg-base-200/70");
    });

    it("compact rows keep their look: no band", async () => {
        settings.journalRows = "compact";
        await show();
        await mount();

        expect(rowOf(COFFEE.index).className).not.toContain("bg-base-200/70");
    });

    it("clips to the engine's count with a +N more row when the client has more lines", async () => {
        shrink = {position: 0, by: 2};
        await show();
        await mount();

        expect(linesUnder(PAYROLL.index)).toHaveLength(4);
        expect(text(screen.getByTestId("posting-more"))).toBe("+3 more");
    });
});

describe("COMPONENT TransactionTable detail keys", () => {
    it("j and k move per transaction, never onto a posting line, and the cursor tints the whole band", async () => {
        await show();
        await mount();

        await press("j");
        expect(document.querySelector("[aria-current='true']")?.getAttribute("data-txn")).toBe(String(PAYROLL.index));
        for (const line of linesUnder(PAYROLL.index)) expect(line.className).toContain("bg-primary/25");
        await press("j");
        expect(document.querySelector("[aria-current='true']")?.getAttribute("data-txn")).toBe(String(COFFEE.index));
        await press("j");
        expect(document.querySelector("[aria-current='true']")?.getAttribute("data-txn")).toBe(String(RECOGNITION.index));
        expect(document.querySelectorAll("[aria-current='true']")).toHaveLength(1);
    });

    it("l shows a one-line transaction's postings and folds an expanded one, announcing each", async () => {
        await show();
        await mount();

        await press("j");
        await press("j");
        await press("l");
        expect(linesUnder(COFFEE.index)).toHaveLength(2);
        expect(notice()).toBe("Showing the postings of Coffee");
        await press("l");
        expect(linesUnder(COFFEE.index)).toHaveLength(0);

        await press("k");
        await press("l");
        expect(rowOf(PAYROLL.index).hasAttribute("data-expanded")).toBe(false);
        expect(notice()).toBe("One line for Payroll run");
    });

    it("L groups by account where one repeats, from the key and from the header's button", async () => {
        await show();
        await mount();

        expect(within(rowOf(PAYROLL.index)).queryByTestId("group-toggle")).toBeNull();
        await press("j");
        expect(keymap.active.some((binding) => binding.keys === "L")).toBe(false);

        await press("j");
        await press("j");
        await press("L");
        const grouped = linesUnder(RECOGNITION.index);
        expect(grouped).toHaveLength(4);
        expect(text(within(grouped[0]).getByTestId("posting-note"))).toBe("3 postings");
        expect(notice()).toBe("Grouped by account");

        await fireEvent.click(within(rowOf(RECOGNITION.index)).getByTestId("group-toggle"));
        expect(linesUnder(RECOGNITION.index)).toHaveLength(6);
        expect(notice()).toBe("Showing every posting");
    });

    it("e edits the description in place, whether the postings show or not; c only on one-line rows", async () => {
        await show();
        await mount();
        expect(editing.canEdit).toBe(true);
        const openEdit = vi.spyOn(txnModal, "openEdit").mockImplementation(() => {});

        await press("j");
        expect(keymap.active.some((binding) => binding.keys === "c")).toBe(false);
        await press("e");
        const header = within(rowOf(PAYROLL.index));
        expect(header.getByLabelText<HTMLInputElement>("Edit description").value).toBe(PAYROLL.description);
        expect(header.queryByLabelText("Edit category")).toBeNull();
        quickEdit.cancel();

        await press("j");
        expect(keymap.active.some((binding) => binding.keys === "c")).toBe(true);
        await press("e");
        expect(within(rowOf(COFFEE.index)).getByLabelText("Edit description")).toBe(document.activeElement);
        expect(within(rowOf(COFFEE.index)).getByLabelText("Edit category")).toBeTruthy();
        expect(openEdit).not.toHaveBeenCalled();
    });

    it("the help sheet says what l, L, d, e and c do now", async () => {
        await show();
        await mount();
        await press("j");

        const label = (keys: string): string | undefined => keymap.active.find((binding) => binding.keys === keys)?.label;
        expect(label("d")).toBe("Show every posting");
        expect(label("l")).toContain("postings");
        expect(label("e")).toBe("Edit description");
    });

    it("forgets l and L when the filter changes", async () => {
        await show();
        await mount();
        await press("j");
        await press("j");
        await press("l");
        expect(linesUnder(COFFEE.index)).toHaveLength(2);

        const {filters} = await import("#lib/stores/filters.svelte.js");
        filters.setRange("2026-01-01", null);
        await tick();

        expect(linesUnder(COFFEE.index)).toHaveLength(0);
    });
});
