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
beforeEach(() => window.addEventListener("keydown", listen));
afterEach(() => {
    window.removeEventListener("keydown", listen);
    cleanup();
    sheet.reset();
    accounts.reset();
    txnModal.close();
    lastChange.reset();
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
    const fifty = (explanations: Record<string, unknown>[], overrides: Record<string, unknown> = {}) =>
        explainedWire(-20000, {explanations, adjustment: {account: "equity:balance adjustments", quantity: cents(-20000), date: "2026-03-31"}, ...overrides});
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

    it("keeps the balancing entry behind Still stuck?, and names the amount and the category", async () => {
        await open(CHECKING, {explain: () => fifty([])});
        await begin();
        await press("f");
        const help = await screen.findByTestId("reconcile-help");
        expect(screen.queryByTestId("reconcile-adjust-write")).toBeNull();
        within(help).getByText("Still stuck?").click();
        const write = await screen.findByTestId("reconcile-adjust-write");
        expect(write.textContent).toContain("200.00");
        expect(help.querySelector<HTMLInputElement>("input")?.value).toBe("equity:balance adjustments");
        const add = vi.spyOn(editing, "add").mockResolvedValue({ok: true, value: 20});
        write.click();
        expect(add.mock.calls[0][0]).toMatchObject({
            date: "2026-03-31",
            postings: [{account: "assets:bank:checking", amount: {commodity: "$"}}, {account: "equity:balance adjustments"}],
        });
    });
});

describe("COMPONENT keeping the ticks", () => {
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

describe("COMPONENT old entries, read-only books, and what changed", () => {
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
