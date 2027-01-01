// The mouse and the keyboard on the list's rows: one click selects or opens a
// field, a second opens the whole transaction, and leaving a field saves it.
// The engine is a fake that answers the way the real one does.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import type {Transaction} from "#lib/domain/types.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {journalView, resetJournalView} from "#lib/stores/journalView.svelte.js";
import {lastChange} from "#lib/stores/lastChange.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {connectFakeEngine, FAKE_ENGINE, FAKE_JOURNAL_INFO} from "#lib/testing/fakeEngine.js";
import {summaryBody, wireRow} from "#lib/testing/journalViewFixture.js";
import {transferHalf} from "#lib/testing/matchFixture.js";
import {queueItemWire, reviewTxnWire, similarWire} from "#lib/testing/reviewFixture.js";
import {txnModal} from "./edit/modalState.svelte";
import {followUps} from "./followUps.svelte";
import {quickEdit} from "./quickEdit.svelte";
import TransactionTable from "./TransactionTable.svelte";

const FILTER = {from: null, to: null, accounts: new Set<string>(), query: ""};
const BAKERY = transferHalf(2, "2026-11-02", "BAKERY 44", "expenses:unknown", 1250);
const RENT = transferHalf(1, "2026-11-01", "Rent", "expenses:rent", 150000);

interface Edit {
    index: number;
    fingerprint: string;
    ops: Record<string, unknown>[];
}
let txns: Transaction[] = [];
let batches: Edit[][] = [];
let statuses: string[] = [];
let generation = 1;
let alike: Transaction[] = [];
let rulesFor: unknown;
/** The one account the rows are a register of. */
let registerOf: string | null = null;
/** Holds the batch's answer back until it is called. */
let hold: Promise<void> | null = null;

/** The entry with `ops` made to it, the few a quick edit sends. */
function edited(txn: Transaction, ops: Edit["ops"]): Transaction {
    return ops.reduce<Transaction>((now, op) => {
        if (op.op === "setDescription") return {...now, description: String(op.description)};
        if (op.op !== "setPostingAccount") return now;
        return {...now, postings: now.postings.map((posting, at) => (at === op.posting ? {...posting, account: String(op.account)} : posting))};
    }, txn);
}

async function load(): Promise<void> {
    journalView.sync(FAKE_ENGINE, `g${generation}`, FILTER);
    await vi.waitFor(() => {
        const [shown, now] = [journalView.rowAt(0)?.txn, txns[0]];
        if (shown?.description !== now?.description || shown?.postings[0]?.account !== now?.postings[0]?.account) throw new Error("not loaded");
    });
    await tick();
}

beforeEach(async () => {
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {configurable: true, get: () => 1024});
    txns = [BAKERY, RENT];
    batches = [];
    statuses = [];
    generation = 1;
    alike = [];
    rulesFor = {index: 2, needsChoice: false, candidates: []};
    hold = null;
    registerOf = null;
    await connectFakeEngine();
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
        const path = new URL(String(input)).pathname;
        const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status});
        const at = `g${generation}`;
        const item = /\/api\/review\/item\/(\d+)$/.exec(path);
        if (item !== null) {
            const txn = txns.find((candidate) => candidate.index === Number(item[1]));
            return txn === undefined ? new Response("gone", {status: 404}) : json({generation: at, item: queueItemWire(txn, {key: "bakery"})});
        }
        if (path.endsWith("/api/transactions/batch")) {
            const {edits} = JSON.parse(String(init?.body)) as {edits: Edit[]};
            batches.push(edits);
            await hold;
            txns = txns.map((txn) => edited(txn, edits.find((edit) => edit.index === txn.index)?.ops ?? []));
            generation += 1;
            const touched = txns.filter((txn) => edits.some((edit) => edit.index === txn.index));
            return json({generation: `g${generation}`, edited: touched.map((txn) => reviewTxnWire(txn)), undo: {id: generation, what: "Changed"}});
        }
        if (init?.method === "PATCH") {
            statuses.push(path);
            return new Response(null, {status: 204});
        }
        if (path.endsWith("/api/transactions")) return new Response("", {status: 405});
        if (path.endsWith("/api/journal")) return json({...FAKE_JOURNAL_INFO, generation: at});
        if (path.endsWith("/api/diagnostics")) return json({count: 0, maxSeverity: null, diagnostics: []});
        if (path.endsWith("/api/journal/rows"))
            return json({
                generation: at,
                total: txns.length,
                offset: 0,
                rows: txns.map((txn) => wireRow(txn)),
                ...(registerOf === null ? {} : {registerOf}),
            });
        if (path.endsWith("/api/journal/summary")) return json({...summaryBody(txns.length), generation: at});
        if (path.endsWith("/api/review/similar-key"))
            return json(
                similarWire(
                    0,
                    alike.map((txn) => reviewTxnWire(txn))
                )
            );
        if (path.includes("/api/review/rules-for/")) return json(rulesFor);
        return new Response(`no route for ${path}`, {status: 404});
    });
    resetJournalView();
    quickEdit.reset();
    followUps.reset();
    lastChange.reset();
    editing.clearNotice();
    await editing.probe();
    await journal.refresh({force: true});
    await load();
    render(TransactionTable);
    await tick();
});
afterEach(() => {
    txnModal.close();
    quickEdit.reset();
    Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
    vi.unstubAllGlobals();
    keymap.reset();
});

const row = (index: number) => within(document.querySelector<HTMLElement>(`tbody tr[data-txn='${index}']`) as HTMLElement);
const cursored = () => document.querySelector("tr[aria-current='true']")?.getAttribute("data-txn");
const description = () => screen.queryByLabelText<HTMLInputElement>("Edit description");
const category = () => screen.queryByLabelText<HTMLInputElement>("Edit category");
/** A press and a click `apart` pixels from the row's corner, as a mouse makes them. */
async function click(target: Element, where: {clientX?: number; detail?: number} = {}): Promise<void> {
    await fireEvent.mouseDown(target, where);
    await fireEvent.click(target, {detail: 1, ...where});
}
/** The click's place holds something else once a field has opened there. */
const later = () => new Promise((done) => setTimeout(done, 600));
const type = (field: HTMLInputElement | null, value: string) => fireEvent.input(field as HTMLInputElement, {target: {value}});
const saved = (count = 1) => vi.waitFor(() => expect(batches).toHaveLength(count));
async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

describe("COMPONENT TransactionTable clicks", () => {
    it("selects the row on one click, and offers Edit details there only", async () => {
        expect(screen.queryByTestId("edit-details")).toBeNull();
        await click(row(1).getByText("2026-11-01"));
        expect(cursored()).toBe("1");
        expect(row(1).getByTestId("edit-details")).toBeTruthy();
        expect(screen.getAllByTestId("edit-details")).toHaveLength(1);
        expect(quickEdit.target).toBeNull();
        await fireEvent.click(screen.getByTestId("edit-details"));
        expect(txnModal.targetIndex).toBe(1);
    });

    it("opens both fields on one click, with the clicked one focused and selected", async () => {
        await click(row(2).getByTestId("row-description"));
        expect(document.activeElement).toBe(description());
        expect(description()?.selectionEnd).toBe("BAKERY 44".length);
        expect(category()?.value).toBe("expenses:unknown");
        expect(screen.getByTestId("quick-strip").textContent?.replace(/\s+/g, " ").trim()).toBe("Edit details Save ↵ Cancel esc");
        quickEdit.cancel();
        await later();
        await click(row(2).getByRole("button", {name: "transfers:cc"}));
        expect(document.activeElement).toBe(category());
        expect(category()?.value).toBe("transfers:cc");
    });

    it("opens the whole transaction on a double click anywhere on the row", async () => {
        const date = row(1).getByText("2026-11-01");
        await click(date);
        expect(txnModal.open).toBe(false);
        await click(date, {detail: 2});
        expect(txnModal.targetIndex).toBe(1);
        expect(batches).toEqual([]);
    });

    it("opens it on a double click on a field too, closing the field its first click opened", async () => {
        await click(row(2).getByTestId("row-description"));
        await click(description() as Element, {detail: 2});
        expect(txnModal.targetIndex).toBe(2);
        expect(quickEdit.target).toBeNull();
        await tick();
        expect(batches).toEqual([]);
    });

    it("leaves a double click in a field that was already open to the field", async () => {
        await click(row(2).getByTestId("row-description"));
        await later();
        await click(description() as Element);
        await click(description() as Element, {detail: 2});
        expect(txnModal.open).toBe(false);
        expect(description()).not.toBeNull();
    });

    it("counts two quick clicks on two rows, or far apart on one, as two clicks", async () => {
        await click(row(1).getByText("2026-11-01"));
        await click(row(2).getByText("2026-11-02"));
        await click(row(2).getByText("2026-11-02"), {clientX: 90});
        expect(txnModal.open).toBe(false);
        expect(cursored()).toBe("2");
    });

    it("counts two quick clicks with a key between them as two", async () => {
        await click(row(2).getByTestId("row-description"));
        await fireEvent.keyDown(description() as Element, {key: "Escape"});
        await click(row(2).getByTestId("row-description"));
        expect(txnModal.open).toBe(false);
        expect(document.activeElement).toBe(description());
    });

    it("does not open anything for two clicks on a row's own button", async () => {
        const status = row(1).getByRole("button", {name: /^Cycle status/});
        await click(status);
        await click(status, {detail: 2});
        expect(txnModal.open).toBe(false);
    });
});

describe("COMPONENT TransactionTable quick edit", () => {
    it("saves both fields with Enter as one write that carries the entry's fingerprint", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await type(category(), "expenses:food");
        await fireEvent.keyDown(description() as Element, {key: "Enter"});
        expect(description()).toBeNull();
        await saved();
        expect(batches[0]).toEqual([
            {
                index: 2,
                fingerprint: "fp-2-0",
                ops: [
                    {op: "setDescription", description: "Corner Bakery"},
                    {op: "setPostingAccount", posting: 0, account: "expenses:food"},
                    // The bank's name, so the rename can be suggested next time.
                    {op: "setTxnTag", name: "payee-key", value: "bakery"},
                ],
            },
        ]);
        await vi.waitFor(() => expect(lastChange.notice?.undo).toMatchObject({what: "Changed"}));
        expect(editing.notice).toBeNull();
    });

    it("shows what was typed while it is being saved, and never the old text again", async () => {
        let go = (): void => {};
        hold = new Promise((done) => (go = done));
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await fireEvent.keyDown(description() as Element, {key: "Enter"});
        expect(row(2).getByTestId("row-description").textContent?.trim()).toBe("Corner Bakery");
        go();
        await saved();
        await vi.waitFor(() => expect(lastChange.notice).not.toBeNull());
        await load();
        expect(row(2).getByTestId("row-description").textContent?.trim()).toBe("Corner Bakery");
        expect(row(2).getByTestId("row-description").className).not.toContain("opacity");
    });

    it("saves on a click away, and only when something changed", async () => {
        await click(row(2).getByTestId("row-description"));
        await fireEvent.blur(description() as Element);
        (document.activeElement as HTMLElement).blur();
        await vi.waitFor(() => expect(description()).toBeNull());
        expect(batches).toEqual([]);

        await later();
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        (document.activeElement as HTMLElement).blur();
        await saved();
    });

    it("saves on a click elsewhere on its own row", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await later();
        const press = new MouseEvent("mousedown", {bubbles: true, cancelable: true});
        row(2).getByText("2026-11-02").dispatchEvent(press);
        // The press keeps the focus, so nothing moves before the click lands.
        expect(press.defaultPrevented).toBe(true);
        await fireEvent.click(row(2).getByText("2026-11-02"));
        await saved();
    });

    it("saves before a button on its row acts, then lets it act", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await click(row(2).getByRole("button", {name: /^Cycle status/}));
        expect(statuses).toEqual([]);
        await saved();
        await vi.waitFor(() => expect(statuses).toHaveLength(1));
    });

    it("leaves the entry alone on Escape and on Cancel", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await fireEvent.keyDown(description() as Element, {key: "Escape"});
        expect(description()).toBeNull();
        expect(cursored()).toBe("2");
        await later();
        await click(row(2).getByTestId("row-description"));
        expect(description()?.value).toBe("BAKERY 44");
        await type(category(), "expenses:food");
        await fireEvent.click(screen.getByTestId("quick-cancel"));
        await later();
        expect(description()).toBeNull();
        expect(batches).toEqual([]);
    });

    it("Tab moves on from description to category to the strip, without saving on the way", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        const inRow = [...document.querySelectorAll<HTMLElement>("[data-quick-edit] input, [data-quick-edit] button")];
        expect(inRow.map((node) => node.getAttribute("aria-label") ?? node.dataset.testid)).toEqual([
            "Edit description",
            "Edit category",
            "quick-details",
            "quick-save",
            "quick-cancel",
        ]);
        for (const node of inRow) node.focus();
        await later();
        expect(description()).not.toBeNull();
        expect(batches).toEqual([]);
    });

    it("saves first when Edit details is pressed with something typed", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await fireEvent.click(screen.getByTestId("quick-details"));
        expect(txnModal.open).toBe(false);
        await vi.waitFor(() => expect(txnModal.targetIndex).toBe(2));
        expect(batches).toHaveLength(1);
    });

    it("treats a category left blank as no change", async () => {
        await press("j");
        await press("c");
        expect(document.activeElement).toBe(category());
        await type(category(), "  ");
        await fireEvent.keyDown(category() as Element, {key: "Escape"});
        await press("c");
        await type(category(), "");
        quickEdit.save();
        await later();
        expect(batches).toEqual([]);
    });

    it("opens the row again once its save has landed", async () => {
        let go = (): void => {};
        hold = new Promise((done) => (go = done));
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await fireEvent.keyDown(description() as Element, {key: "Enter"});
        await press("e");
        expect(description()).toBeNull();
        go();
        await saved();
        await vi.waitFor(() => expect(lastChange.notice).not.toBeNull());
        await load();
        expect(description()?.value).toBe("Corner Bakery");
        expect(quickEdit.changed).toBe(false);
    });

    it("writes nothing when the entry at its index is no longer the one it opened on", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await vi.waitFor(() => expect(quickEdit.changed).toBe(true));
        quickEdit.cancel();
        await tick();
        // The file changed before the page heard of it.
        txns = [{...RENT, index: 2}, BAKERY];
        await later();
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Corner Bakery");
        await fireEvent.keyDown(description() as Element, {key: "Enter"});
        await vi.waitFor(() => expect(editing.notice?.message).toMatch(/journal changed/));
        expect(batches).toEqual([]);
        expect(row(2).getByTestId("row-description").textContent?.trim()).toBe("BAKERY 44");
    });
});

describe("COMPONENT TransactionTable in one account's register", () => {
    const CHECKING = "assets:checking";
    const amount = (cents: number) => transferHalf(0, "2026-11-03", "", "a", cents).postings[0].amounts;
    /** An entry of these postings, in cents. */
    const entry = (index: number, ...postings: [string, number][]): Transaction => ({
        ...transferHalf(index, "2026-11-03", `Entry ${index}`, "a", 0),
        postings: postings.map(([account, cents]) => ({account, amounts: amount(cents), status: "unmarked", comment: "", tags: []})),
    });
    /** The accounts on a row: what its chips, to be clicked for the category, are of. */
    const names = (index: number) =>
        [...document.querySelectorAll<HTMLElement>(`tr[data-txn='${index}'] button[title^='Edit category']`)].map((chip) =>
            chip.title.replace("Edit category · ", "")
        );

    async function show(of: string | null, ...entries: Transaction[]): Promise<void> {
        registerOf = of;
        txns = entries;
        generation += 1;
        await load();
        await vi.waitFor(() => expect(journalView.registerOf).toBe(of));
    }

    it("leaves the account out of the rows, and says so in the heading alone", async () => {
        const entries = [
            entry(1, ["expenses:food", 500], [CHECKING, -500]),
            entry(2, [CHECKING, 9000], ["income:salary", -12000], ["expenses:tax", 3000]),
            entry(3, [CHECKING, -700], ["assets:checking:joint", 700]),
        ];
        await show(null, ...entries);
        expect(screen.getByRole("columnheader", {name: "Accounts"})).toBeTruthy();
        expect(names(1)).toEqual([CHECKING, "expenses:food"]);

        await show(CHECKING, ...entries);
        expect(screen.getByRole("columnheader", {name: "Other accounts"}).title).toContain(CHECKING);
        expect(names(1)).toEqual(["expenses:food"]);
        expect(row(1).getByLabelText("to")).toBeTruthy();
        expect(names(2)).toEqual(["income:salary", "expenses:tax"]);
        expect(row(2).getByLabelText("from")).toBeTruthy();
        // What came into the account, not the $120.00 of the whole entry.
        expect(row(2).getByText("$90.00")).toBeTruthy();
        // All of it is in the account: shown as ever.
        expect(names(3)).toEqual([CHECKING, "assets:checking:joint"]);
        expect(row(1).getByText("$5.00")).toBeTruthy();
    });

    it.each([
        ["first", [CHECKING, -500], ["expenses:unknown", 300], ["expenses:home", 200]],
        ["in the middle", ["expenses:unknown", 300], [CHECKING, -500], ["expenses:home", 200]],
        ["last", ["expenses:unknown", 300], ["expenses:home", 200], [CHECKING, -500]],
    ] as [string, ...[string, number][]][])("changes the posting that was clicked with the account's own %s", async (_where, ...postings) => {
        await show(CHECKING, entry(1, ...postings));
        for (const [account, typed] of [
            ["expenses:unknown", "expenses:food"],
            ["expenses:home", "expenses:garden"],
        ]) {
            await click(row(1).getByRole("button", {name: account}));
            expect(category()?.value).toBe(account);
            await type(category(), typed);
            await fireEvent.keyDown(category() as Element, {key: "Enter"});
            await vi.waitFor(() => expect(lastChange.notice?.undo).toMatchObject({what: "Changed"}));
            const at = postings.findIndex(([name]) => name === account);
            expect(batches.at(-1)?.[0]?.ops).toEqual([{op: "setPostingAccount", posting: at, account: typed}]);
            lastChange.reset();
            await load();
            await later();
        }
        expect(txns[0]?.postings.find((posting) => posting.account === CHECKING)?.amounts[0]?.qty.m).toBe(-500n);
        expect(names(1)).toEqual(["expenses:food", "expenses:garden"]);
    });

    it("opens the category that shows from the keyboard, where the money came from too", async () => {
        await show(CHECKING, entry(1, [CHECKING, 9000], ["income:unknown", -9000]));
        await press("j");
        await press("c");
        expect(category()?.value).toBe("income:unknown");
        // The account left out stays out while the field is open.
        expect(document.querySelector("tr[data-quick-editing]")?.textContent).not.toContain(CHECKING);
        await type(category(), "income:salary");
        await fireEvent.keyDown(category() as Element, {key: "Enter"});
        await saved();
        expect(batches[0]?.[0]?.ops).toEqual([{op: "setPostingAccount", posting: 1, account: "income:salary"}]);
    });

    it("keeps every account when every posting shows", async () => {
        settings.journalDetail = true;
        try {
            await show(CHECKING, entry(1, ["expenses:food", 500], [CHECKING, -500]));
            expect(screen.getByRole("columnheader", {name: "Accounts"})).toBeTruthy();
            expect(names(1)).toEqual([CHECKING, "expenses:food"]);
        } finally {
            settings.journalDetail = false;
        }
    });
});

describe("COMPONENT TransactionTable after a quick edit", () => {
    const keys = () => lastChange.notice?.offers.map((offer) => offer.keys);
    async function recategorise(): Promise<void> {
        await press("g");
        await press("g");
        await press("c");
        await type(category(), "expenses:food");
        quickEdit.save();
        await saved();
    }

    it("offers the same change for similar entries, and makes it as one more change", async () => {
        const other = {...BAKERY, index: 7, description: "BAKERY 51"};
        alike = [BAKERY, other];
        await recategorise();
        await vi.waitFor(() => expect(lastChange.notice?.offers[0]?.label).toBe("Also change 1 like it"));
        lastChange.notice?.offers[0]?.run();
        await saved(2);
        expect(batches[1]).toEqual([{index: 7, fingerprint: "fp-7-0", ops: [{op: "setPostingAccount", posting: 0, account: "expenses:food"}]}]);
    });

    it("offers a rule when a rules file made the entry, named for the payee and not its store number", async () => {
        rulesFor = {
            index: 2,
            needsChoice: false,
            candidates: [
                {
                    rulesId: "import/card.csv.rules",
                    label: "card.csv.rules",
                    account1: "transfers:cc",
                    family: "card",
                    familySize: 1,
                    year: null,
                    recommended: true,
                    reasons: ["It posts to transfers:cc."],
                    fields: ["date", "description", "amount"],
                    matchField: "description",
                },
            ],
        };
        await recategorise();
        await vi.waitFor(() => expect(lastChange.notice?.offers[0]?.label).toBe("Always do this for BAKERY"));
        expect(followUps.rule).toBeNull();
        lastChange.notice?.offers[0]?.run();
        expect(followUps.rule?.choice.recommended).toBe("import/card.csv.rules");
        expect(document.activeElement).toBe(document.body);
    });

    it("stays quiet for a payee whose offers were closed", async () => {
        alike = [{...BAKERY, index: 7}];
        await recategorise();
        await vi.waitFor(() => expect(keys()).toEqual(["A"]));
        lastChange.dismiss();
        await load();
        await press("c");
        await type(category(), "expenses:treats");
        quickEdit.save();
        await saved(2);
        await later();
        expect(keys()).toEqual([]);
    });
});

describe("COMPONENT a quick edit when the books are locked", () => {
    const unsaved = () => unsavedNow().map((edit) => edit.what);

    it("is asked about while it is typed and until it is written", async () => {
        let land = (): void => {};
        hold = new Promise((done) => (land = done));
        await click(row(2).getByTestId("row-description"));
        expect(unsaved()).toEqual([]);
        await type(description(), "Bakery");
        expect(unsaved()).toEqual(["the transaction"]);
        const saving = unsavedNow()[0]?.save?.();
        await saved();
        expect(unsaved()).toEqual(["the transaction"]);
        land();
        expect(await saving).toBe(true);
        expect(unsaved()).toEqual([]);
        expect(txns[0]?.description).toBe("Bakery");
    });

    it("says when it can't be saved, and is forgotten when that is chosen", async () => {
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Bakery");
        unsavedNow()[0]?.discard?.();
        expect(unsaved()).toEqual([]);
        await later();
        // Deleted elsewhere, though the list still shows it.
        txns = txns.filter((txn) => txn.index !== 1);
        await click(row(1).getByTestId("row-description"));
        await type(description(), "The rent");
        expect(await unsavedNow()[0]?.save?.()).toBe(false);
        expect(batches).toEqual([]);
    });

    it("keeps the books open when the write fails while the question is up", async () => {
        // Deleted elsewhere, though the list still shows it.
        txns = txns.filter((txn) => txn.index !== 1);
        await click(row(1).getByTestId("row-description"));
        await type(description(), "The rent");
        quickEdit.save();
        const [asked] = unsavedNow();
        expect(asked?.what).toBe("the transaction");
        await later();
        expect(unsaved()).toEqual([]);
        expect(await asked?.save?.()).toBe(false);
        // The next edit is one of its own.
        await click(row(2).getByTestId("row-description"));
        await type(description(), "Bakery");
        expect(await unsavedNow()[0]?.save?.()).toBe(true);
    });

    it("locks once the edit it asked about is saved, though one before it was not", async () => {
        // Deleted elsewhere, though the list still shows it.
        txns = txns.filter((txn) => txn.index !== 1);
        await click(row(1).getByTestId("row-description"));
        await type(description(), "The rent");
        quickEdit.save();
        quickEdit.open({txn: BAKERY, half: false, focus: "description", description: true, account: null});
        await later();
        quickEdit.description = "Bakery";
        expect(await unsavedNow()[0]?.save?.()).toBe(true);
        expect(batches).toHaveLength(1);
    });

    it("keeps the books open when an edit still being saved is lost", async () => {
        txns = txns.filter((txn) => txn.index !== 1);
        await click(row(1).getByTestId("row-description"));
        await type(description(), "The rent");
        quickEdit.save();
        quickEdit.open({txn: BAKERY, half: false, focus: "description", description: true, account: null});
        quickEdit.description = "Bakery";
        expect(await unsavedNow()[0]?.save?.()).toBe(false);
    });
});
