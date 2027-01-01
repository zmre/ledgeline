// The reconcile page over a stubbed engine: the whole of it from the keyboard,
// what survives a change to the books, and what each state says.
//
// jsdom has no layout, so nothing here is about where things are. Invented data.

import {cleanup, render, screen, waitFor, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {txnModal} from "#lib/journal/edit/modalState.svelte.js";
import {accounts} from "#lib/reconcile/accounts.svelte.js";
import {SAVE_AFTER_MS, sheet} from "#lib/reconcile/sheet.svelte.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {journal} from "#lib/stores/journal.svelte.js";
import {lastChange} from "#lib/stores/lastChange.svelte.js";
import {fakeGoto, fakePage} from "#lib/testing/fakeRoute.svelte.js";
import {accountsWire, accountWire, cents, explainedWire, rowWire, sessionWire} from "#lib/testing/reconcileFixture.js";
import {connectReconcileEngine, type ReconcileEngine} from "#lib/testing/reconcileEngine.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import Page from "./+page.svelte";

vi.mock("$app/state", async () => ({page: (await import("#lib/testing/fakeRoute.svelte.js")).fakePage}));
vi.mock("$app/navigation", async () => ({goto: (await import("#lib/testing/fakeRoute.svelte.js")).fakeGoto}));

const CHECKING = "/reconcile?account=assets:bank:checking&commodity=$";

/** Opening $1,000.00; ticking all but the check comes to $690.00. */
const MARCH = [
    rowWire("grocer", "2026-03-10", "Green Grocer", -10000, {index: 10, status: "cleared", ticked: true, fromBank: true}),
    rowWire("card", "2026-03-20", "Card payment", -20000, {index: 11, others: ["liabilities:visa"], fromBank: true}),
    rowWire("check", "2026-03-28", "Check to landlord", -30000, {index: 12, code: "1007", others: ["expenses:rent"]}),
    rowWire("fee", "2026-03-31", "Bank fee", -1000, {index: 13, others: ["expenses:fees"]}),
];

let engine: ReconcileEngine;

async function open(href: string, setup: Partial<ReconcileEngine> = {}): Promise<void> {
    engine = await connectReconcileEngine({
        accounts: accountsWire([accountWire(), accountWire({account: "liabilities:visa", kind: "card", owed: true, reconciled: null, balance: cents(-17460)})]),
        session: () => sessionWire(MARCH),
        ...setup,
    });
    vi.spyOn(editing, "canEdit", "get").mockReturnValue(true);
    void fakeGoto(href);
    render(Page);
}

async function press(key: string, init: KeyboardEventInit = {}): Promise<void> {
    const target = document.activeElement ?? document.body;
    target.dispatchEvent(new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true, ...init}));
    await tick();
    await tick();
}

async function type(text: string): Promise<void> {
    const field = document.activeElement as HTMLInputElement;
    field.value = text;
    field.dispatchEvent(new Event("input", {bubbles: true}));
    await tick();
}

/** Enter in a field sends its form, as a browser does; jsdom leaves that to us. */
async function enterInForm(): Promise<void> {
    (document.activeElement as HTMLInputElement).form?.requestSubmit();
    await tick();
}

const text = (id: string): string => screen.getByTestId(id).textContent?.replace(/\s+/g, " ").trim() ?? "";
const rowNames = (): (string | null)[] => [...document.querySelectorAll("[data-row]")].map((row) => row.getAttribute("data-row"));
const ticks = (): (string | null)[] =>
    [...document.querySelectorAll<HTMLElement>("[data-row]")].filter((row) => row.querySelector("input")!.checked).map((row) => row.getAttribute("data-row"));
const at = (): string | null => document.querySelector("[data-row][aria-current]")?.getAttribute("data-row") ?? null;

/** Through the statement form, to the entries. */
async function begin(balance = "690"): Promise<void> {
    await screen.findByTestId("statement-form");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("statement-balance")));
    await type(balance);
    await enterInForm();
    await screen.findByTestId("reconcile-bar");
    await waitFor(() => expect(document.activeElement?.closest("[data-row]")).not.toBeNull());
}

const listen = (event: KeyboardEvent): void => void keymap.handle(event);
beforeEach(() => {
    // Dates of another year are shown with it, so the clock stays in the fixtures' year.
    vi.setSystemTime(new Date(2026, 11, 5, 12));
    window.addEventListener("keydown", listen);
});
afterEach(() => {
    window.removeEventListener("keydown", listen);
    cleanup();
    sheet.reset();
    accounts.reset();
    txnModal.close();
    lastChange.reset();
    editing.clearNotice();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    keymap.reset();
});

describe("COMPONENT choosing an account", () => {
    it("says where each one stands and opens one from the keyboard", async () => {
        await open("/reconcile");
        const list = await screen.findByTestId("reconcile-accounts");
        expect(list.textContent).toContain("Reconciled through Feb 28 · 4 entries since");
        expect(list.textContent).toContain("Never reconciled");
        // A card's balance is what is owed.
        expect(list.textContent).toContain("174.60");
        await press("j");
        await press("j");
        await press("Enter");
        expect(fakePage.url.searchParams.get("account")).toBe("liabilities:visa");
    });

    it("marks the ones half done and the ones that changed", async () => {
        await open("/reconcile", {accounts: accountsWire([accountWire({changed: true, draft: {date: "2026-03-31", ticked: 12}})])});
        const list = await screen.findByTestId("reconcile-accounts");
        expect(list.textContent).toContain("Changed since");
        expect(list.textContent).toContain("In progress · 12 ticks");
    });

    it("keeps the other accounts out of the way until they are asked for", async () => {
        await open("/reconcile", {accounts: accountsWire([accountWire(), accountWire({account: "assets:house", kind: "other"})])});
        await screen.findByTestId("reconcile-accounts");
        expect(screen.queryByText("House")).toBeNull();
        await press("a");
        expect(screen.getByText("House")).toBeTruthy();
    });

    it("says what to do when no account is a bank or a card", async () => {
        await open("/reconcile", {accounts: accountsWire([])});
        expect((await screen.findByTestId("reconcile-no-accounts")).textContent).toContain("Set account types");
    });
});

describe("COMPONENT a statement, from the keyboard alone", () => {
    it("goes from the balance to Finish, and says what was done", async () => {
        await open(CHECKING);
        await begin();
        expect(text("reconcile-period")).toContain("March 31");
        // The cleared entry starts ticked, and the cursor is on the first row.
        expect(ticks()).toEqual(["grocer"]);
        expect(at()).toBe("grocer");
        expect(screen.getByTestId("reconcile-finish")).toHaveProperty("disabled", true);

        await press("j");
        await press(" ");
        expect([ticks(), at()]).toEqual([["grocer", "card"], "check"]);
        await press("j");
        await press(" ");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        expect(text("reconcile-difference")).toContain("0.00");
        expect(text("reconcile-standing")).toContain("Everything matches: 3 entries add up to your statement.");
        expect(text("reconcile-standing")).toContain("1 entry hasn't reached the bank yet.");

        await press("Enter", {ctrlKey: true});
        await screen.findByTestId("reconcile-finished");
        expect(engine.to("/api/reconcile/finish")[0].body).toMatchObject({
            statement: {mantissa: "690", places: 0},
            ticked: ["grocer", "card", "fee"],
            revision: "r1",
            markCleared: true,
            // By which "it hasn't come yet" is judged.
            today: localToday(),
        });
        expect(text("reconcile-finished")).toContain("Checking is reconciled through March 31.");
    });

    it("ticks at once, before anything is sent", async () => {
        await open(CHECKING);
        await begin();
        engine.sent.length = 0;
        await press("j");
        await press(" ");
        expect(ticks()).toEqual(["grocer", "card"]);
        expect(engine.sent).toEqual([]);
    });

    it("ticks down to the cursor with Shift+Space, and all or none with A", async () => {
        await open(CHECKING);
        await begin();
        await press("j");
        await press("j");
        await press(" ", {shiftKey: true, code: "Space"});
        expect(ticks()).toEqual(["grocer", "card", "check"]);
        await press("A", {shiftKey: true});
        expect(ticks()).toEqual(rowNames());
        await press("A", {shiftKey: true});
        expect(ticks()).toEqual([]);
    });

    it("finds an amount and ticks the only one that has it, staying in the field", async () => {
        await open(CHECKING);
        await begin();
        await press("/");
        const field = screen.getByTestId("reconcile-find");
        expect(document.activeElement).toBe(field);
        await type("200");
        expect(rowNames()).toEqual(["card"]);
        await press("Enter");
        expect(rowNames()).toHaveLength(4);
        expect(ticks()).toEqual(["grocer", "card"]);
        expect(document.activeElement).toBe(field);
        await type("nobody");
        await press("Enter");
        expect(text("reconcile-said")).toContain("No entry here is like that");
        // Escape clears the field, then leaves it, and never the page.
        await press("Escape");
        await press("Escape");
        expect(fakePage.url.searchParams.get("account")).toBe("assets:bank:checking");
    });

    it("opens the entry under the cursor, and a new one with the account filled in", async () => {
        await open(CHECKING);
        await begin();
        const edit = vi.spyOn(txnModal, "openEdit").mockImplementation(() => {});
        const add = vi.spyOn(txnModal, "openAdd").mockImplementation(() => {});
        await press("j");
        await press("Enter");
        expect(edit).toHaveBeenCalledWith(11);
        await press("n");
        expect(add).toHaveBeenCalledWith({date: "2026-03-31", account: "assets:bank:checking", commodity: "$", amount: ""});
    });

    it("says why an entry can't be opened", async () => {
        await open(CHECKING, {session: () => sessionWire([{...MARCH[0], locked: "csv"}])});
        await begin();
        await press("Enter");
        expect(text("reconcile-said")).toContain("straight from a CSV file");
    });

    it("leaves with Escape and keeps the ticks", async () => {
        await open(CHECKING);
        await begin();
        await press("j");
        await press(" ");
        await press("Escape");
        expect(fakePage.url.search).toBe("");
        await waitFor(() => expect(engine.to("/api/reconcile/draft").at(-1)?.body.ticked).toEqual(["grocer", "card"]));
    });
});

describe("COMPONENT what the statement says", () => {
    it("shows last time beside it, and refuses what is not an amount", async () => {
        await open(CHECKING);
        await screen.findByTestId("statement-form");
        expect(text("statement-previous")).toContain("Feb 28");
        expect(text("statement-previous")).toContain("$1,000.00");
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("statement-balance")));
        await enterInForm();
        expect(screen.getByRole("alert").textContent).toContain("What balance does the statement end with?");
        expect(screen.queryByTestId("reconcile-bar")).toBeNull();
    });

    it("offers a first statement what the cleared entries come to, and starts from them", async () => {
        await open(CHECKING, {session: () => sessionWire(MARCH, {previous: null, opening: cents(0)})});
        const offer = await screen.findByTestId("starting-point");
        expect(offer.textContent).toContain("marked cleared through March 31 come to");
        screen.getByTestId("starting-point-yes").click();
        await screen.findByTestId("reconcile-bar");
        expect(ticks()).toEqual(["grocer"]);
        expect(text("reconcile-standing")).toContain("Everything matches");
    });

    it("asks a card what is owed, and shows its charges as the statement does", async () => {
        const rows = [rowWire("diner", "2026-03-02", "Diner", -4000), rowWire("refund", "2026-03-05", "Refund", 1000)];
        await open("/reconcile?account=liabilities:visa&commodity=$", {
            session: () => sessionWire(rows, {account: "liabilities:visa", owed: true, opening: cents(-10000), previous: null}),
        });
        expect((await screen.findByTestId("statement-form")).textContent).toContain("What you owe");
        await begin("130");
        await press("A", {shiftKey: true});
        expect(document.querySelector("[data-row=diner]")?.textContent).toMatch(/\b40\.00/);
        expect(document.querySelector("[data-row=refund]")?.textContent).toMatch(/-10\.00/);
        expect(text("reconcile-standing")).toContain("Everything matches");
        expect(engine.to("/api/reconcile/explain").at(-1)?.body.statement).toEqual({mantissa: "130", places: 0});
        // So that a day of another year is said with its year.
        expect(engine.to("/api/reconcile/explain").at(-1)?.body.today).toBe(localToday());
    });

    it("picks up a statement half done on another day", async () => {
        const draft = {date: "2026-03-12", reopen: null, statement: cents(90000), ticked: ["grocer"], lost: []};
        const asked: (string | null)[] = [];
        await open(CHECKING, {
            session: (query) => {
                expect(query.get("today")).toBe(localToday());
                asked.push(query.get("date"));
                return sessionWire(MARCH, {date: query.get("date"), draft});
            },
        });
        await screen.findByTestId("reconcile-bar");
        expect(asked).toEqual(["2026-03-31", "2026-03-12"]);
        expect(text("reconcile-period")).toContain("March 12");
    });

    it("takes the last statement back only after a second press", async () => {
        await open(CHECKING);
        const last = await screen.findByTestId("statement-last");
        expect(last.textContent).toContain("Something wrong with February?");
        within(last).getByText("Take it back").click();
        await tick();
        expect(engine.to("/api/reconcile/remove")).toEqual([]);
        within(last).getByText("Take it back").click();
        await waitFor(() => expect(engine.to("/api/reconcile/remove")[0].body).toEqual({account: "assets:bank:checking", commodity: "$", date: "2026-02-28"}));
    });
});

describe("COMPONENT when it is off", () => {
    const fifty = (explanations: Record<string, unknown>[], overrides: Record<string, unknown> = {}) => explainedWire(-20000, {explanations, ...overrides});
    const UNTICKED = {kind: "unticked", fact: false, message: "Is “Card payment” on your statement?", entries: [], fix: {type: "tick", ids: ["card", "fee"]}};

    it("opens the help with f, and a number takes the suggestion", async () => {
        await open(CHECKING, {explain: () => fifty([UNTICKED])});
        await begin();
        await press("f");
        await screen.findByText("Is “Card payment” on your statement?");
        await press("1");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        expect(screen.queryByTestId("reconcile-help")).toBeNull();
    });

    it("deletes one entry however often its key is pressed, and says which text it means", async () => {
        const twice = {
            kind: "duplicate",
            fact: false,
            message: "Is “Card payment” in your books twice?",
            entries: [],
            fix: {type: "delete", index: 11, fingerprint: "fp-11"},
        };
        let land: () => void = () => {};
        await open(CHECKING, {
            explain: () => fifty([twice]),
            remove: () => new Promise((resolve) => (land = () => resolve({deletedIndex: 11, remaining: 3}))),
        });
        await begin();
        await press("f");
        await screen.findByText("Is “Card payment” in your books twice?");
        // The one that is left reads the same, and moves up into its place.
        const left = [MARCH[0], {...MARCH[1], id: "twin", index: 11}, MARCH[2], MARCH[3]];
        engine.session = () => sessionWire(left, {revision: "r2"});
        await press("1");
        await press("1", {repeat: true});
        await press("1");
        await waitFor(() => expect(engine.to("/api/transactions/11")).toHaveLength(1));
        land();
        await waitFor(() => expect(rowNames()).toContain("twin"));
        // It isn't offered again until it has been looked for again.
        await press("1");
        expect(engine.to("/api/transactions/11").map((request) => request.query)).toEqual(["?fingerprint=fp-11"]);
    });

    it("answers Finish with the help while it doesn't match", async () => {
        await open(CHECKING, {explain: () => fifty([UNTICKED])});
        await begin();
        await press("Enter", {ctrlKey: true});
        expect(await screen.findByTestId("reconcile-help")).toBeTruthy();
        expect(engine.to("/api/reconcile/finish")).toEqual([]);
    });

    it("says when the search stopped early, instead of that nothing fits", async () => {
        await open(CHECKING, {explain: () => fifty([], {partial: true})});
        await begin();
        await press("f");
        expect((await screen.findByTestId("reconcile-partial")).textContent).toContain("this may not be everything");
        expect(screen.queryByText(/Nothing in your books/)).toBeNull();
    });

    it("offers the entries that come to the statement by themselves, and never ticks them unasked", async () => {
        await open(CHECKING, {explain: () => fifty([], {exact: {which: "fromBank", ids: ["grocer", "card", "fee"]}})});
        await begin();
        await screen.findByTestId("reconcile-exact");
        expect(ticks()).toEqual(["grocer"]);
        expect(text("reconcile-standing")).toContain("The entries that came from your bank come to your statement exactly.");
        await press("y");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        expect(engine.to("/api/reconcile/finish")).toEqual([]);
    });
});

describe("COMPONENT writing the difference off", () => {
    const ADJUSTED = rowWire("adjustment", "2026-03-31", "Balance adjustment", -21000, {index: 14, status: "cleared", others: ["equity:balance adjustments"]});
    /** The books have the entry once it is asked for. */
    const writes = {
        adjust: () => {
            engine.session = () => sessionWire([...MARCH, ADJUSTED], {revision: "r2"});
            return {generation: "fake-2", undo: {id: 8, what: "Added Balance adjustment"}};
        },
    };
    const asked = () => engine.to("/api/reconcile/adjust");

    it("opens with a, says what it will do without the search, and leaves only Finish", async () => {
        await open(CHECKING, {...writes, explain: () => ({status: 500, message: "the search is down"})});
        await begin();
        await press("a");
        expect(text("reconcile-adjust")).toContain(
            "your books show $210.00 more than the statement. An entry of $210.00, dated March 31 and named “Balance adjustment”, will bring the difference to zero"
        );
        const write = screen.getByTestId("reconcile-adjust-write");
        expect(document.activeElement).toBe(write);
        // What a screen reader says of the button is all of it.
        const described = (write.getAttribute("aria-describedby") ?? "").split(" ");
        expect(described.map((id) => document.getElementById(id)?.textContent?.trim())).toEqual([
            expect.stringContaining("more than the statement"),
            "It goes against equity:balance adjustments.",
            expect.stringContaining("keeps it out of your income and spending"),
        ]);

        write.click();
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("reconcile-finish")));
        expect(asked().map(({body}) => [body.against, body.revision, body.ticked])).toEqual([["equity:balance adjustments", "r1", ["grocer"]]]);
        expect(ticks()).toEqual(["grocer", "adjustment"]);
        expect(screen.queryByTestId("reconcile-adjust")).toBeNull();
        expect(text("reconcile-difference")).toBe("$0.00");

        // Ticks that change afterwards leave the entry as it is.
        await press("A", {shiftKey: true});
        expect(asked()).toHaveLength(1);
        expect(screen.queryByTestId("reconcile-adjust")).toBeNull();
        expect(text("reconcile-difference")).toBe("$510.00");
    });

    it("can be undone, added and undone again, and is named once", async () => {
        await open(CHECKING, writes);
        await begin();
        const undone = async (generation: string) => {
            engine.session = () => sessionWire(MARCH, {revision: generation});
            await engine.moveOn(generation);
            await waitFor(() => expect(rowNames()).not.toContain("adjustment"));
        };
        const added = async () => {
            await press("a");
            screen.getByTestId("reconcile-adjust-write").click();
            await waitFor(() => expect(ticks()).toEqual(["grocer", "adjustment"]));
        };
        await added();
        await undone("fake-7");
        expect(within(screen.getByTestId("reconcile-lost")).getAllByRole("listitem")).toHaveLength(1);
        await added();
        // It is back, so it isn't missing.
        expect(screen.queryByTestId("reconcile-lost")).toBeNull();
        await undone("fake-8");
        expect(within(screen.getByTestId("reconcile-lost")).getAllByRole("listitem")).toHaveLength(1);
    });

    it("ticks nothing of another program's when the books turn out to have changed", async () => {
        await open(CHECKING, {
            adjust: () => {
                engine.generation = "fake-9";
                engine.session = () => sessionWire([...MARCH, rowWire("theirs", "2026-03-30", "Bakery", -500, {index: 20})], {revision: "r2"});
                return {status: 409, message: "The entries changed."};
            },
        });
        await begin();
        await press("a");
        screen.getByTestId("reconcile-adjust-write").click();
        await waitFor(() => expect(rowNames()).toContain("theirs"));
        await waitFor(() => expect(editing.busy).toBe(false));
        expect(ticks()).toEqual(["grocer"]);
    });

    it("writes one entry however often it is pressed, and a held Enter goes no further", async () => {
        await open(CHECKING, writes);
        await begin();
        await press("a");
        const write = screen.getByTestId("reconcile-adjust-write");
        write.click();
        write.click();
        await press("Enter", {repeat: true});
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("reconcile-finish")));
        await press("Enter", {repeat: true});
        await press(" ", {repeat: true});
        expect(asked()).toHaveLength(1);
        expect(engine.to("/api/reconcile/finish")).toEqual([]);
        await press("Enter");
        await waitFor(() => expect(engine.to("/api/reconcile/finish")).toHaveLength(1));
    });

    it("takes another account, and Escape goes back without writing", async () => {
        await open(CHECKING, writes);
        await begin();
        screen.getByTestId("reconcile-adjust-open").click();
        await tick();
        const field = () => screen.getByRole("combobox", {name: "Against this account"});
        field().focus();
        await press("Escape");
        expect(screen.queryByTestId("reconcile-adjust")).toBeNull();
        await waitFor(() => expect(document.activeElement?.closest("[data-row]")).not.toBeNull());

        await press("a");
        field().focus();
        await type("");
        expect(screen.getByTestId<HTMLButtonElement>("reconcile-adjust-write").disabled).toBe(true);
        await type("expenses:unknown");
        await enterInForm();
        await waitFor(() => expect(asked()[0]?.body.against).toBe("expenses:unknown"));
    });

    it("is offered in the help too, with the same form", async () => {
        await open(CHECKING, writes);
        await begin();
        await press("f");
        within(await screen.findByTestId("reconcile-help"))
            .getByTestId("reconcile-adjust-open")
            .click();
        await tick();
        expect(screen.getAllByTestId("reconcile-adjust")).toHaveLength(1);
        expect(screen.queryByTestId("reconcile-help")).toBeNull();
        await press("Escape");
        expect(screen.getByTestId("reconcile-help")).toBeTruthy();
    });

    it("says why it was refused, in the form", async () => {
        const message = "nothing was written: checking is the account you are reconciling, so choose another one";
        await open(CHECKING, {adjust: () => ({status: 400, message})});
        await begin();
        await press("a");
        screen.getByTestId("reconcile-adjust-write").click();
        expect((await screen.findByTestId("reconcile-adjust-refused")).textContent).toBe("Checking is the account you are reconciling, so choose another one.");
        expect(ticks()).toEqual(["grocer"]);
    });

    it.each([
        ["100.00", "less", "$100.00"],
        ["-50.00", "more", "$50.00"],
    ])("counts what is owed the way a card's statement does: %s", async (owed, way, off) => {
        // Nothing is ticked, so nothing is owed yet.
        await open("/reconcile?account=liabilities:visa&commodity=$", {
            session: () =>
                sessionWire([rowWire("shop", "2026-03-10", "Tailor", -900)], {account: "liabilities:visa", owed: true, previous: null, opening: cents(0)}),
        });
        await begin(owed);
        await press("a");
        expect(text("reconcile-adjust")).toContain(`your books show you owing ${off} ${way} than the statement.`);
    });

    it.each([
        ["it matches", "900", true],
        ["nothing can be written", "690", false],
    ])("isn't there when %s", async (_when, balance, canFinish) => {
        await open(CHECKING, {...writes, accounts: accountsWire([accountWire()], {canFinish})});
        await begin(balance);
        await press("a");
        expect(screen.queryByTestId("reconcile-adjust-open")).toBeNull();
        expect(screen.queryByTestId("reconcile-adjust")).toBeNull();
    });
});

describe("COMPONENT keeping the ticks", () => {
    it("says which ticks are lost apart from the ones there are", async () => {
        await open(CHECKING);
        await begin();
        engine.session = () => sessionWire(MARCH.slice(1), {revision: "r2"});
        await engine.moveOn("fake-9");
        await screen.findByTestId("reconcile-lost");
        sheet.replace(["card"]);
        await waitFor(() => expect(engine.to("/api/reconcile/draft").at(-1)?.body).toMatchObject({ticked: ["card"], lost: ["grocer"]}), {
            timeout: SAVE_AFTER_MS + 1000,
        });
    });

    it("saves them a moment after the last one, once", async () => {
        await open(CHECKING);
        await begin();
        await waitFor(() => expect(engine.to("/api/reconcile/draft")).toHaveLength(1), {timeout: SAVE_AFTER_MS + 1000});
        engine.sent.length = 0;
        await press("A", {shiftKey: true});
        await press("A", {shiftKey: true});
        await press(" ");
        await waitFor(() => expect(engine.to("/api/reconcile/draft").map((put) => put.body.ticked)).toEqual([["grocer"]]), {timeout: SAVE_AFTER_MS + 1000});
    });

    it("has Lock Books ask about what isn't kept yet", async () => {
        const unsaved = (): string[] => unsavedNow().map((edit) => edit.what);
        await open(CHECKING);
        await screen.findByTestId("statement-form");
        expect(unsaved()).toEqual([]);
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("statement-balance")));
        await type("690");
        expect(unsaved()).toEqual(["the statement’s balance"]);
        await enterInForm();
        await screen.findByTestId("reconcile-bar");
        expect(unsaved()).toEqual(["the entries you’ve ticked"]);
        expect(await unsavedNow()[0]?.save?.()).toBe(true);
        expect(engine.to("/api/reconcile/draft")).toHaveLength(1);
        expect(unsaved()).toEqual([]);

        engine.draft = () => ({status: 500, message: "There's no room left."});
        await press(" ");
        expect(await unsavedNow()[0]?.save?.()).toBe(false);
        expect(unsaved()).toEqual(["the entries you’ve ticked"]);
        unsavedNow()[0]?.discard?.();
        expect(unsaved()).toEqual([]);
    });

    it("keeps them when another program changes the books, and names the ones that went", async () => {
        await open(CHECKING);
        await begin();
        await press("A", {shiftKey: true});
        engine.session = () => sessionWire([rowWire("new", "2026-03-02", "Bakery", -500), ...MARCH.slice(1)], {revision: "r2"});
        await engine.moveOn("fake-9");
        await waitFor(() => expect(rowNames()).toEqual(["new", "card", "check", "fee"]));
        expect(ticks()).toEqual(["card", "check", "fee"]);
        expect(text("reconcile-lost")).toContain("Green Grocer");
        within(screen.getByTestId("reconcile-lost")).getByText("OK").click();
        await tick();
        expect(screen.queryByTestId("reconcile-lost")).toBeNull();
    });

    it("says so when Finish finds the books changed, writes nothing, and finishes on the next press", async () => {
        let revision = "r1";
        await open(CHECKING, {
            session: () => sessionWire(MARCH, {revision}),
            finish: (body) =>
                body.revision === "r2"
                    ? {
                          generation: "fake-2",
                          account: body.account,
                          commodity: "$",
                          date: "2026-03-31",
                          statement: cents(69000),
                          ticked: 3,
                          marked: 2,
                          outstanding: 1,
                          index: 3,
                      }
                    : {status: 409, message: "The entries changed."},
        });
        await begin();
        await press("A", {shiftKey: true});
        await press("j");
        await press("j");
        await press(" ");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        revision = "r2";
        await press("Enter", {ctrlKey: true});
        await waitFor(() => expect(text("reconcile-notice")).toContain("nothing was written"));
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        await press("Enter", {ctrlKey: true});
        await screen.findByTestId("reconcile-finished");
    });

    it("goes back to the ticks when Finish is undone", async () => {
        await open(CHECKING);
        await begin();
        await press("A", {shiftKey: true});
        await press("j");
        await press("j");
        await press(" ");
        await press("Enter", {ctrlKey: true});
        await screen.findByTestId("reconcile-finished");
        await press("z");
        await screen.findByTestId("reconcile-bar");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
    });
});

/** Pick another last day, as the date box says it. */
async function pickDate(day: string): Promise<void> {
    const box = screen.getByTestId<HTMLInputElement>("statement-date");
    box.value = day;
    box.dispatchEvent(new Event("input", {bubbles: true}));
    box.dispatchEvent(new Event("change", {bubbles: true}));
    await tick();
}

/** March as the engine reads it for `date`: only what is dated by then. */
const through = (query: URLSearchParams, overrides: Record<string, unknown> = {}) => {
    const date = query.get("date") ?? "";
    return sessionWire(
        MARCH.filter((row) => (row.date as string) <= date),
        {date, ...overrides}
    );
};

const keptDays = (): unknown[] => engine.to("/api/reconcile/draft").map((put) => put.body.date);

async function hidePage(state: "hidden" | "visible" = "hidden"): Promise<void> {
    vi.spyOn(document, "visibilityState", "get").mockReturnValue(state);
    document.dispatchEvent(new Event("visibilitychange"));
    await tick();
}

describe("COMPONENT which statement an account opens on", () => {
    const DONE = {date: "2026-03-31", statement: cents(69000), state: "matches", off: null, index: 9};
    /** Reconciled through March: no earlier day can be a statement's last. */
    const after = (query: URLSearchParams, overrides: Record<string, unknown> = {}) =>
        (query.get("date") ?? "") <= "2026-03-31" ? {status: 409, message: "it is reconciled through March 31 already"} : through(query, overrides);

    it("tries the day after the last one when the suggested day is reconciled already", async () => {
        await open(CHECKING, {accounts: accountsWire([accountWire({reconciled: DONE})]), session: (query) => after(query)});
        await screen.findByTestId("statement-form");
        expect(screen.getByTestId("statement-date")).toHaveProperty("value", "2026-04-01");
    });

    it("lets go of a half-done statement that was reconciled some other way, and says so", async () => {
        const draft = {date: "2026-03-12", reopen: null, statement: cents(90000), ticked: ["grocer"], lost: []};
        await open(CHECKING, {accounts: accountsWire([accountWire({reconciled: DONE})]), session: (query) => after(query, {draft})});
        await screen.findByTestId("statement-form");
        expect(text("statement-notice")).toContain(
            "ending March 12, can't be picked up again, so its ticks were dropped. It is reconciled through March 31 already."
        );
        expect(engine.to("/api/reconcile/draft").map(({method, query}) => [method, new URLSearchParams(query).get("account")])).toEqual([
            ["DELETE", "assets:bank:checking"],
        ]);
    });

    it("keeps a half-done statement it couldn't read, saves nothing over it, and reads it on the next try", async () => {
        const draft = {date: "2026-03-31", reopen: null, statement: cents(69000), ticked: ["grocer", "card"], lost: []};
        let held = true;
        await open(CHECKING, {
            session: (query) => (held ? {status: 500, message: "the ticks kept on this device couldn't be read (it is in use)"} : through(query, {draft})),
        });
        const failed = await screen.findByTestId("reconcile-error");
        expect(failed.textContent).toContain("couldn't be read");
        held = false;
        within(failed).getByText("Try again").click();
        await screen.findByTestId("reconcile-bar");
        expect(ticks()).toEqual(["grocer", "card"]);
        expect(engine.to("/api/reconcile/draft")).toEqual([]);
    });

    it("throws away the draft of the statement being done again, and no other", async () => {
        await open(`${CHECKING}&date=2026-03-31&reopen=1`);
        await begin();
        screen.getByText("Start over").click();
        await tick();
        screen.getByText("Start over").click();
        await screen.findByTestId("statement-form");
        const dropped = engine.to("/api/reconcile/draft").find(({method}) => method === "DELETE");
        expect(new URLSearchParams(dropped?.query).get("reopen")).toBe("2026-03-31");
    });
});

describe("COMPONENT changing what the statement says", () => {
    it("goes back with Escape to the day and the ticks there were", async () => {
        await open(CHECKING, {session: (query) => through(query)});
        await begin();
        await press("A", {shiftKey: true});
        await press("j");
        await press("j");
        await press(" ");
        await press("b");
        await pickDate("2026-04-30");
        await waitFor(() => expect(sheet.session?.date).toBe("2026-04-30"));
        await press("Escape");
        await screen.findByTestId("reconcile-bar");
        expect(text("reconcile-period")).toContain("March 31");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        await press("Enter", {ctrlKey: true});
        await screen.findByTestId("reconcile-finished");
        expect(engine.to("/api/reconcile/finish")[0].body.date).toBe("2026-03-31");
        expect(keptDays().filter((date) => date !== "2026-03-31")).toEqual([]);
    });

    it("keeps every tick when the day is changed and changed back", async () => {
        await open(CHECKING, {session: (query) => through(query)});
        await begin();
        await press("A", {shiftKey: true});
        await press("b");
        await pickDate("2026-03-05");
        await waitFor(() => expect(sheet.session?.date).toBe("2026-03-05"));
        await pickDate("2026-03-31");
        await waitFor(() => expect(sheet.session?.date).toBe("2026-03-31"));
        await enterInForm();
        await screen.findByTestId("reconcile-bar");
        expect(ticks()).toEqual(rowNames());
        expect(screen.queryByTestId("reconcile-notice")).toBeNull();
        expect(screen.queryByTestId("reconcile-lost")).toBeNull();
    });

    it("says which ticks an earlier day leaves out", async () => {
        await open(CHECKING, {session: (query) => through(query)});
        await begin();
        await press("A", {shiftKey: true});
        await press("b");
        await pickDate("2026-03-22");
        await waitFor(() => expect(sheet.session?.date).toBe("2026-03-22"));
        await enterInForm();
        await screen.findByTestId("reconcile-bar");
        expect(ticks()).toEqual(["grocer", "card"]);
        expect(text("reconcile-notice")).toContain("2 entries you had ticked are dated after March 22");
        expect(screen.queryByTestId("reconcile-lost")).toBeNull();
    });

    it("starts ticking though the books changed while the day was being read", async () => {
        let land: (() => void) | null = null;
        await open(CHECKING, {
            session: (query) =>
                query.get("date") === "2026-04-30" && land === null ? new Promise((resolve) => (land = () => resolve(through(query)))) : through(query),
        });
        await screen.findByTestId("statement-form");
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("statement-balance")));
        await type("690");
        screen.getByTestId<HTMLInputElement>("statement-date").value = "2026-04-30";
        screen.getByTestId("statement-date").dispatchEvent(new Event("input", {bubbles: true}));
        await tick();
        await enterInForm();
        await waitFor(() => expect(land).not.toBeNull());
        await engine.moveOn("fake-9");
        (land as unknown as () => void)();
        await screen.findByTestId("reconcile-bar");
        expect(text("reconcile-period")).toContain("April 30");
    });

    it("says a day that hasn't come can't end a statement, without asking the engine", async () => {
        const asked: (string | null)[] = [];
        await open(CHECKING, {
            session: (query) => {
                asked.push(query.get("date"));
                return through(query);
            },
        });
        await screen.findByTestId("statement-form");
        const year = Number(localToday().slice(0, 4)) + 1;
        await pickDate(`${year}-03-31`);
        expect(screen.getByRole("alert").textContent).toBe(`March 31, ${year} hasn't come yet, so no statement can end on it. Check the date.`);
        await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("statement-balance")));
        await type("690");
        await enterInForm();
        expect(screen.getByRole("alert").textContent).toContain("hasn't come yet");
        expect(asked).toEqual(["2026-03-31"]);
    });
});

describe("COMPONENT leaving in a hurry, and answers that don't come", () => {
    it("keeps the ticks as soon as the page is out of sight, however many, and says when they are kept", async () => {
        const many = Array.from({length: 4000}, (_, i) =>
            rowWire(`an-entry-with-a-fingerprint-${i}`, "2026-03-05", "Many", -1, {index: 100 + i, group: "older"})
        );
        await open(CHECKING, {session: () => sessionWire([...many, ...MARCH])});
        await begin();
        sheet.set(
            many.map((row) => String(row.id)),
            true
        );
        engine.sent.length = 0;
        await hidePage();
        await waitFor(() => expect(engine.to("/api/reconcile/draft")).toHaveLength(1));
        const [put] = engine.to("/api/reconcile/draft");
        // A request that outlives its page is refused over 64 KB.
        expect(JSON.stringify(put.body).length).toBeGreaterThan(64 * 1024);
        expect(put.keepalive).toBe(false);
        await waitFor(() => expect(text("reconcile-kept")).toBe("Your ticks are kept on this device."));
        window.dispatchEvent(new Event("pagehide"));
        expect(engine.to("/api/reconcile/draft")).toHaveLength(1);
    });

    it("sends what isn't kept yet with a request that outlives the page", async () => {
        await open(CHECKING, {draft: () => new Promise(() => {})});
        await begin();
        await press("j");
        await press(" ");
        await hidePage();
        await waitFor(() => expect(engine.to("/api/reconcile/draft")).toHaveLength(1));
        window.dispatchEvent(new Event("pagehide"));
        expect(engine.to("/api/reconcile/draft").map((put) => [put.keepalive, put.body.ticked])).toEqual([
            [false, ["grocer", "card"]],
            [true, ["grocer", "card"]],
        ]);
    });

    it("tries again when the page is back, after a save that failed", async () => {
        let fails = true;
        await open(CHECKING, {draft: () => (fails ? {status: 500, message: "the disk is full"} : {})});
        await begin();
        await hidePage();
        await waitFor(() => expect(text("reconcile-kept")).toContain("the disk is full"));
        fails = false;
        await hidePage("visible");
        await waitFor(() => expect(text("reconcile-kept")).toBe("Your ticks are kept on this device."));
    });

    it("says when the books couldn't be read again, and reads them when asked", async () => {
        await open(CHECKING);
        await begin();
        engine.session = () => ({status: 500, message: "the journal is locked"});
        await engine.moveOn("fake-9");
        const unread = await screen.findByTestId("reconcile-unread");
        expect(unread.textContent).toContain("The journal is locked.");
        expect(ticks()).toEqual(["grocer"]);
        engine.session = () => sessionWire(MARCH.slice(0, 2), {revision: "r2"});
        within(unread).getByText("Try again").click();
        await waitFor(() => expect(rowNames()).toEqual(["grocer", "card"]));
        expect(screen.queryByTestId("reconcile-unread")).toBeNull();
    });

    it("never says everything still matches about books it couldn't read again", async () => {
        await open(CHECKING, {finish: () => ({status: 409, message: "The entries changed."})});
        await begin();
        sheet.replace(["grocer", "card", "fee"]);
        engine.session = () => ({status: 500, message: "the journal is locked"});
        await press("Enter", {ctrlKey: true});
        await waitFor(() => expect(text("reconcile-notice")).toContain("nothing was written"));
        expect(text("reconcile-notice")).toContain("couldn't be read again");
        expect(text("reconcile-notice")).not.toContain("still matches");
    });

    it("takes no ticks while the statement is being written", async () => {
        let land: () => void = () => {};
        await open(CHECKING, {finish: () => new Promise((resolve) => (land = () => resolve({status: 422, message: "not now"})))});
        await begin();
        sheet.replace(["grocer", "card", "fee"]);
        await press("Enter", {ctrlKey: true});
        await waitFor(() => expect(engine.to("/api/reconcile/finish")).toHaveLength(1));
        await press("j");
        await press(" ");
        await press("b");
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
        land();
        await waitFor(() => expect(text("reconcile-notice")).toContain("not now"));
        expect(ticks()).toEqual(["grocer", "card", "fee"]);
    });

    it("forgets about ticking a new entry when its editor is closed without one", async () => {
        await open(CHECKING);
        await begin();
        await press("n");
        await waitFor(() => expect(txnModal.open).toBe(true));
        txnModal.close();
        await tick();
        // Something else is written from this page, and brings an entry with it.
        engine.session = () => sessionWire([...MARCH, rowWire("new", "2026-03-30", "Bakery", -500, {index: 20})], {revision: "r2"});
        engine.generation = "fake-9";
        await editing.write(() => Promise.resolve({}));
        await waitFor(() => expect(rowNames()).toContain("new"));
        expect(ticks()).toEqual(["grocer"]);
    });
});

describe("COMPONENT old entries, read-only books, and what changed", () => {
    const OLD = Array.from({length: 612}, (_, i) => rowWire(`old${i}`, "2019-05-01", "Old", -100, {group: "older", index: 100 + i}));

    it("draws the first of many found, and the rest when asked", async () => {
        await open(CHECKING, {session: () => sessionWire([...OLD, ...MARCH])});
        await begin();
        await press("/");
        await type("old");
        expect(screen.getByTestId("reconcile-rows").textContent).toContain("612 entries found");
        expect(rowNames()).toHaveLength(200);
        expect(text("fold-current")).toContain("412 more found");
        within(screen.getByTestId("fold-current")).getByRole("button").click();
        await tick();
        expect(rowNames()).toHaveLength(400);
        // Enter goes to the first that is still to be ticked, though it isn't one of those drawn.
        sheet.set(
            OLD.slice(0, 500).map((row) => String(row.id)),
            true
        );
        screen.getByTestId("reconcile-find").focus();
        await press("Enter");
        await waitFor(() => expect(at()).toBe("old500"));
        expect(rowNames()).toHaveLength(401);
    });

    it("brings out one old entry to show it, not all of them", async () => {
        const show = {
            kind: "sameSize",
            fact: false,
            message: "Is it this old one?",
            entries: [{index: 103, date: "2019-05-01", description: "Old", quantity: cents(-100), account: "assets:bank:checking"}],
            fix: {type: "show"},
        };
        await open(CHECKING, {session: () => sessionWire([...OLD, ...MARCH]), explain: () => explainedWire(-20000, {explanations: [show]})});
        await begin();
        await press("f");
        await screen.findByText("Is it this old one?");
        await press("1");
        await waitFor(() => expect(at()).toBe("old3"));
        expect(rowNames()).toEqual(["old3", "grocer", "card", "check", "fee"]);
        expect(text("fold-older")).toContain("611 more older entries");
    });

    it("takes with a number what the help shows beside it, on read-only books too", async () => {
        const idea = (message: string, fix: Record<string, unknown>) => ({kind: "duplicate", fact: false, message, entries: [], fix});
        await open(CHECKING, {
            accounts: accountsWire([accountWire()], {canFinish: false}),
            explain: () =>
                explainedWire(-20000, {
                    explanations: [idea("Twice?", {type: "delete", index: 11, fingerprint: "fp-11"}), idea("On it?", {type: "tick", ids: ["card"]})],
                }),
        });
        await begin();
        await press("f");
        await screen.findByText("On it?");
        expect(screen.queryByText("Twice?")).toBeNull();
        await press("1");
        expect(ticks()).toEqual(["grocer", "card"]);
        expect(engine.to("/api/transactions/11")).toEqual([]);
    });

    it("folds years of entries nobody reconciled, and finishes without them", async () => {
        const old = Array.from({length: 612}, (_, i) => rowWire(`old${i}`, "2019-05-01", "Old", -100, {group: "older", index: 100 + i}));
        await open(CHECKING, {session: () => sessionWire([...old, ...MARCH])});
        await begin();
        expect(text("fold-older")).toContain("612 older entries were never reconciled");
        expect(rowNames()).toHaveLength(4);
        await press("A", {shiftKey: true});
        await press("j");
        await press("j");
        await press(" ");
        expect(text("reconcile-standing")).toContain("Everything matches");
        // They are not checks in the post.
        expect(text("reconcile-standing")).toContain("1 entry hasn't");
        expect(screen.getByTestId("reconcile-finish")).toHaveProperty("disabled", false);
        await press("o");
        expect(rowNames()).toHaveLength(204);
    });

    it("lets read-only books be checked and never finished", async () => {
        await open(CHECKING, {accounts: accountsWire([accountWire()], {canFinish: false})});
        await begin();
        expect(screen.queryByTestId("reconcile-finish")).toBeNull();
        expect(text("reconcile-readonly")).toContain("read-only");
        await press("j");
        await press(" ");
        expect(ticks()).toEqual(["grocer", "card"]);
        await press("Enter", {ctrlKey: true});
        expect(engine.to("/api/reconcile/finish")).toEqual([]);
        // Nor is there anywhere to keep the ticks.
        await new Promise((done) => setTimeout(done, SAVE_AFTER_MS + 100));
        expect(engine.to("/api/reconcile/draft")).toEqual([]);
    });

    const PERIOD = {account: "assets:bank:checking", commodity: "$", date: "2026-02-28", index: 3, statement: cents(100000), off: cents(-500)};
    const CAUSE = {
        index: 21,
        fingerprint: "fp-21",
        date: "2026-02-14",
        description: "Florist",
        quantity: cents(-500),
        uncleared: true,
        likeIndex: null,
        whole: true,
    };

    it("names what a finished statement is off by and what it could be, and puts it right with one key", async () => {
        await open(`${CHECKING}&changed=1`, {changed: [{...PERIOD, likely: [CAUSE]}]});
        const period = await screen.findByTestId("changed-period");
        expect(period.textContent).toContain("February 28 no longer matches your Checking statement.");
        expect(period.textContent).toContain("Florist");
        expect(period.textContent).toContain("Never marked cleared");
        await press("w");
        await waitFor(() => expect(engine.to("/api/reconcile/absorb")[0].body).toEqual({entries: [{index: 21, fingerprint: "fp-21"}]}));
        await press("r");
        expect(fakePage.url.searchParams.get("reopen")).toBe("1");
    });

    it("deletes one entry for two presses, even before the list is read again", async () => {
        await open(`${CHECKING}&changed=1`, {changed: [{...PERIOD, likely: [CAUSE]}]});
        await screen.findByTestId("changed-period");
        // The list is slow to come back, and until then it still has the entry.
        const answering = globalThis.fetch;
        vi.stubGlobal("fetch", (...args: Parameters<typeof fetch>) => (String(args[0]).includes("/changed") ? new Promise(() => {}) : answering(...args)));
        await press("x");
        await press("x");
        await waitFor(() => expect(editing.busy).toBe(false));
        expect(journal.generation).toBe("fake-1+");
        await press("x");
        expect(engine.to("/api/transactions/21").map((request) => request.query)).toEqual(["?fingerprint=fp-21"]);
    });

    it("shows every account's changed statements when the address names none", async () => {
        const card = {...PERIOD, account: "liabilities:visa", date: "2026-01-31", likely: [{...CAUSE, index: 30}]};
        await open("/reconcile?changed=1", {changed: [{...PERIOD, likely: [CAUSE]}, card]});
        const periods = await screen.findAllByTestId("changed-period");
        expect(periods.map((period) => period.querySelector("h2")?.textContent)).toEqual([
            "February 28 no longer matches your Checking statement.",
            "January 31 no longer matches your Visa statement.",
        ]);
        // On a card, money spent reads as the statement prints it.
        expect(periods[1].textContent).toContain("$5.00");
        await press("j");
        await press("x");
        expect(periods[1].querySelector("[aria-current]")).not.toBeNull();
    });

    it("says it can't name an entry that was changed or deleted", async () => {
        await open(`${CHECKING}&changed=1`, {changed: [{...PERIOD, likely: []}]});
        expect((await screen.findByTestId("changed-period")).textContent).toContain("Nothing stands out");
        expect(journal.generation).not.toBeNull();
    });
});
