// Moving a whole book of records in without touching the mouse: from the first
// name to check, through the records that can't be read, to Import and what
// arrived. The store is real, and so are the keys: each press is a DOM event on
// whatever has the focus, and the window's handler is the app's own.
//
// Every test uses its own stage id: the store is a module singleton that reads
// a stage once.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {bookArrival, bookCheck, bookCommit, bookEngine, bookPreview, bookSource, bookUnmapped, type Asked} from "#lib/testing/bookFixture.js";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import {importStore} from "../importStore.svelte";
import {qbJournalStore} from "../qbJournalStore.svelte";
import QbJournalPanel from "./QbJournalPanel.svelte";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));

const CHECKING = bookSource("Everyday", {role: "account", kind: "bank", group: "accounts", account: "assets:bank:everyday", total: "1200.00"});
const TINKER = bookCheck("Tinkering", "Its name reads like a transfer or a correction, though its entries don't.");
const JAR = bookCheck("Penny Jar", "Transfers name this account, but the file doesn't hold it.", {
    role: "transfer-target",
    kind: "tracked",
    account: "assets:Penny Jar",
});
const SOURCES = [CHECKING, TINKER, JAR, bookSource("Garden"), bookSource("Garden:Seeds"), bookSource("Wages", {kind: "income", account: "income:Wages"})];
const NO_DATE = {
    id: "a-1",
    line: 40,
    account: "Everyday",
    text: "Dsomeday\nT-3.00",
    reason: '"someday" isn\'t a date',
    fix: "date",
    amount: "-3.00",
    reconciled: false,
};
const NO_AMOUNT = {
    id: "b-1",
    line: 52,
    account: "Everyday",
    text: "D1/2/25\nTten",
    reason: '"ten" isn\'t an amount',
    fix: "amount",
    amount: null,
    reconciled: true,
};
const BEYOND = {id: "c-1", line: 60, account: null, text: "Q", reason: "no date and no amount", fix: null, amount: null, reconciled: false};

/** Mount the panel on a stage of its own, and wait for its names. */
async function mount(
    stageId: string,
    over: Record<string, unknown> = {},
    {commit, more, accountNames = []}: {commit?: Record<string, unknown> | Response; more?: Record<string, unknown>; accountNames?: string[]} = {}
): Promise<{asked: Asked[]; held: {preview: Record<string, unknown>; commit?: Record<string, unknown> | Response}}> {
    const held = {preview: bookPreview(stageId, {sources: SOURCES, ...over}), commit};
    const engine = bookEngine(held, {"/version": "1.52", ...more});
    vi.stubGlobal("fetch", engine.fetch);
    if (settings.serverUrl === null) await settings.setServerUrl(FAKE_ENGINE);
    render(QbJournalPanel, {props: {stageId, format: "qif", filename: "Household.qif", accountNames}});
    await vi.waitFor(() => expect(screen.getByTestId("qb-journal-panel")).toBeTruthy());
    await tick();
    await tick();
    return {asked: engine.asked, held};
}

/** A key pressed on whatever has the focus. */
async function press(...keys: string[]): Promise<void> {
    for (const key of keys) {
        const meta = key.startsWith("mod+");
        const event = new KeyboardEvent("keydown", {key: meta ? key.slice(4) : key, ctrlKey: meta, bubbles: true, cancelable: true});
        (document.activeElement ?? document.body).dispatchEvent(event);
        await tick();
        await tick();
    }
}

async function type(text: string): Promise<void> {
    await fireEvent.input(document.activeElement as HTMLInputElement, {target: {value: text}});
}

const row = (name: string): HTMLElement => {
    const found = screen.getAllByTestId("book-row").find((item) => item.dataset.name === name);
    if (found === undefined) throw new Error(`no row for ${name}`);
    return found;
};
const current = (): string | undefined => document.querySelector<HTMLElement>('[aria-current="true"]')?.dataset.name;
const accountOf = (name: string): string => within(row(name)).getByTestId("book-account").textContent?.trim() ?? "";
const sent = (asked: readonly Asked[], end: string): Record<string, unknown> => {
    const last = asked.filter((one) => one.path.endsWith(end)).at(-1);
    if (last === undefined) throw new Error(`nothing sent to ${end}`);
    return last.body;
};

const onKey = (event: KeyboardEvent): void => keymap.handle(event);
beforeEach(() => window.addEventListener("keydown", onKey));
afterEach(() => {
    window.removeEventListener("keydown", onKey);
    keymap.reset();
    vi.unstubAllGlobals();
});

describe("COMPONENT BookMap: from the first question to Import, by keyboard", () => {
    it("starts at the first name to check, and y takes each as shown until Import has the focus", async () => {
        const {asked} = await mount("walk-1");
        expect(current()).toBe("Tinkering");
        expect(document.activeElement).toBe(row("Tinkering"));
        expect(screen.getByTestId("qb-import-note").textContent).toContain("2 names to check");

        await press("y");
        expect(current()).toBe("Penny Jar");
        expect(row("Tinkering").dataset.settled).toBe("true");
        await press("y");
        expect(document.activeElement).toBe(screen.getByTestId("qb-commit"));
        expect(screen.getByTestId("qb-import-note").textContent?.trim()).toBe("Nothing is written until you press Import.");
        expect(asked.some(({path}) => path.endsWith("/commit"))).toBe(false);

        await press("mod+Enter");
        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        // Every name the screen showed an account for, so what is written is what was shown.
        expect(sent(asked, "/commit").mapping).toEqual({
            Everyday: {account: "assets:bank:everyday"},
            Tinkering: {account: "expenses:Tinkering"},
            "Penny Jar": {account: "assets:Penny Jar"},
            Garden: {account: "expenses:Garden"},
            "Garden:Seeds": {account: "expenses:Garden:Seeds"},
            Wages: {account: "income:Wages"},
        });
    });

    it("answers a row too tall to be seen whole, once its beginning is on screen", async () => {
        const {asked} = await mount("map-tall");
        const row = document.activeElement as HTMLElement;
        const box = {top: 8, bottom: 8 + window.innerHeight * 2, height: window.innerHeight * 2} as DOMRect;
        vi.spyOn(row, "getBoundingClientRect").mockReturnValue(box);
        await press("y");
        await qbJournalStore.settled();
        expect(asked.at(-1)?.body.mapping).toHaveProperty("Tinkering");
    });

    it("writes once when the import key is held or pressed again", async () => {
        const {asked} = await mount("map-twice");
        await press("mod+Enter", "mod+Enter", "mod+Enter");
        await screen.findByTestId("qb-result");
        expect(asked.filter(({path}) => path.endsWith("/commit"))).toHaveLength(1);
    });

    it("leaves the arrow keys to a control that uses them", async () => {
        await mount("own-1", {canKeep: true, source: "qb-journal-xlsx"});
        const before = current();
        const radio = screen.getByTestId("qb-mode-rename");
        const arrow = (): boolean => radio.dispatchEvent(new KeyboardEvent("keydown", {key: "ArrowUp", bubbles: true, cancelable: true}));
        radio.focus();
        expect(arrow()).toBe(true);
        expect(current()).toBe(before);
        await press("j");
        expect(current()).not.toBe(before);
    });

    it("imports without an answer to every question, and says that they go in as shown", async () => {
        const {asked} = await mount("walk-2");
        expect(screen.getByTestId<HTMLButtonElement>("qb-commit").disabled).toBe(false);
        await press("mod+Enter");
        await vi.waitFor(() => expect(screen.getByTestId("qb-result")).toBeTruthy());
        expect(sent(asked, "/commit").mapping).toMatchObject({Tinkering: {account: "expenses:Tinkering"}});
    });

    it("changes an account with Enter, keeps the answered row in its place, and undoes it with z", async () => {
        const {asked} = await mount("edit-1", {}, {accountNames: ["expenses:hobbies"]});
        await press("Enter");
        const field = screen.getByRole<HTMLInputElement>("combobox", {name: "Account for Tinkering"});
        expect(document.activeElement).toBe(field);
        expect(field.value).toBe("expenses:Tinkering");
        await type("expenses:hobbies");
        await press("Escape", "Enter");

        expect(accountOf("Tinkering")).toBe("expenses:hobbies");
        expect(current()).toBe("Penny Jar");
        const checks = within(screen.getByTestId("qb-unmapped")).getAllByTestId("book-row");
        expect(checks.map((item) => item.dataset.name)).toEqual(["Tinkering", "Penny Jar"]);
        await vi.waitFor(() => expect(sent(asked, "/preview").mapping).toEqual({Tinkering: {account: "expenses:hobbies"}}));

        await press("k", "z");
        await vi.waitFor(() => expect(accountOf("Tinkering")).toBe("expenses:Tinkering"));
        expect(row("Tinkering").dataset.settled).toBe("false");
    });

    it("refuses an account hledger couldn't read, on the row, and Escape leaves it as it was", async () => {
        await mount("edit-2");
        await press("Enter");
        await type("expenses:a;b");
        await press("Escape", "Enter");
        expect(screen.getByTestId("book-row-problem").textContent).toContain(";");
        await press("Escape");
        await vi.waitFor(() => expect(screen.queryByTestId("book-row-problem")).toBeNull());
        expect(accountOf("Tinkering")).toBe("expenses:Tinkering");
    });

    it("says what a name is with t and a digit, in words with no accounting terms, and asks for its account", async () => {
        const {asked} = await mount("kind-1");
        await press("t");
        const picker = screen.getByTestId("kind-picker");
        expect(document.activeElement).toBe(picker);
        expect(picker.textContent).toContain("What you paid for");
        expect(picker.textContent).not.toMatch(/equity|liabilit/i);

        await press("5");
        expect(screen.queryByTestId("kind-picker")).toBeNull();
        expect(within(row("Tinkering")).getByTestId("book-kind").textContent).toContain("Correction to match the bank");
        await vi.waitFor(() => expect(accountOf("Tinkering")).toBe("equity:adjustments:Tinkering"));
        expect(sent(asked, "/preview").mapping).toEqual({Tinkering: {kind: "adjustment"}});
        expect(document.activeElement).toBe(row("Tinkering"));
    });

    it("answers several at once, and says when names become one account", async () => {
        await mount("several-1");
        await press("x", "j", "x");
        expect(screen.getByTestId("book-selection").textContent).toContain("2 names selected");
        await press("Enter");
        await type("expenses:odds and ends");
        await press("Escape", "Enter");
        expect(accountOf("Tinkering")).toBe("expenses:odds and ends");
        expect(accountOf("Penny Jar")).toBe("expenses:odds and ends");
        expect(screen.getByTestId("book-shared-note").textContent).toBe("2 names become one account, expenses:odds and ends.");
        expect(within(row("Penny Jar")).getByTestId("book-shared").textContent).toContain("Tinkering");
        expect(screen.queryByTestId("book-selection")).toBeNull();
    });

    it("shows a few entries with e, and hides them with Escape", async () => {
        const examples = {examples: [{date: "2025-03-04", payee: "Copper Fox Tools", memo: "clamps", number: "212", amount: "-1240.00", others: ["Everyday"]}]};
        await mount("examples-1", {}, {more: {"/examples": examples}});
        expect(screen.queryByTestId("book-examples")).toBeNull();
        await press("e");
        await vi.waitFor(() => expect(screen.getByTestId("book-examples").textContent).toContain("Copper Fox Tools"));
        const shown = screen.getByTestId("book-examples").textContent ?? "";
        for (const part of ["2025-03-04", "No. 212, clamps", "with Everyday", "-1,240.00"]) expect(shown).toContain(part);
        await press("Escape");
        expect(screen.queryByTestId("book-examples")).toBeNull();
        expect(document.activeElement).toBe(row("Tinkering"));
    });

    it("keeps the names it is sure of folded, shows them with v, and finds one with /", async () => {
        await mount("find-1");
        expect(screen.getByTestId("book-sure").textContent).toContain("3");
        expect(screen.getAllByTestId("book-row")).toHaveLength(3);
        await press("v");
        expect(screen.getAllByTestId("book-row")).toHaveLength(6);
        await press("v", "/");
        expect(document.activeElement).toBe(screen.getByTestId("book-find"));
        await type("seed");
        expect(screen.getAllByTestId("book-row").map((item) => item.dataset.name)).toEqual(["Garden:Seeds"]);
        await press("Enter");
        expect(current()).toBe("Garden:Seeds");
        await press("Escape");
        expect(screen.getAllByTestId("book-row")).toHaveLength(3);
    });

    it("has nothing to ask of a clean file: Import has the focus at once", async () => {
        await mount("clean-1", {sources: [CHECKING, bookSource("Garden")]});
        expect(document.activeElement).toBe(screen.getByTestId("qb-commit"));
        expect(screen.queryByTestId("qb-unmapped")).toBeNull();
    });
});

describe("COMPONENT BookMap: a name with no account", () => {
    it("holds Import back, says so, and the import key goes to it", async () => {
        const {asked} = await mount("none-1", {
            source: "quickbooks-journal",
            sourceLabel: "QuickBooks",
            sources: [bookSource("Garden"), bookUnmapped("3100 Owner")],
        });
        expect(accountOf("3100 Owner")).toBe("Choose an account");
        expect(screen.getByTestId<HTMLButtonElement>("qb-commit").disabled).toBe(true);
        expect(screen.getByTestId("qb-import-note").textContent).toContain("1 name needs an account first.");
        await press("mod+Enter");
        expect(asked.some(({path}) => path.endsWith("/commit"))).toBe(false);
        expect(current()).toBe("3100 Owner");
        // There is nothing to accept, so y asks for one.
        await press("y");
        await type("equity:owner");
        await press("Escape", "Enter");
        await vi.waitFor(() => expect(screen.getByTestId<HTMLButtonElement>("qb-commit").disabled).toBe(false));
    });
});

describe("COMPONENT BookMap: a record with a second fault", () => {
    it("takes its correction away once only the file can put it right", async () => {
        const {held} = await mount("two-faults", {problems: [NO_AMOUNT], problemCount: 1});
        await fireEvent.click(screen.getByTestId("book-fix"));
        expect(screen.getByRole("textbox", {name: "Amount"})).toBeTruthy();
        held.preview = {...held.preview, problems: [{...NO_AMOUNT, reason: "two of its amounts can't be read", fix: null}]};
        await qbJournalStore.refreshPreviewQuietly(FAKE_ENGINE, "two-faults");
        await vi.waitFor(() => expect(screen.getByTestId("book-effect").textContent).toContain("Only the file can put it right"));
        expect(screen.queryByTestId("book-fix")).toBeNull();
        expect(screen.queryByRole("textbox", {name: "Amount"})).toBeNull();
    });
});

describe("COMPONENT BookMap: reconciled totals", () => {
    const entry = {
        account: "assets:bank:everyday",
        sources: ["Everyday"],
        through: "2025-05-31",
        balance: "$980.00",
        message: "Everyday: reconciled in the QIF file through May 31, 2025, balance $980.00. Does that match your last statement?",
    };

    it("says when an earlier import's balance is corrected in the same save", async () => {
        const message =
            "Everyday: this adds entries from before Jan 12, 2026, so the balance an earlier import wrote for that day is corrected to include them.";
        await mount("match-corrects", {reconciled: [{...entry, through: null, balance: null, corrects: "2026-01-12", message}]});
        expect(screen.getByTestId("book-reconciled").textContent).toContain("This adds entries from before Jan 12, 2026, so the balance an earlier import");
        expect(screen.queryByTestId("book-matches-yes")).toBeNull();
    });

    it("tells what is reconciled apart from the whole balance", async () => {
        const whole = {
            names: ["Everyday"],
            account: "assets:bank:everyday",
            inFile: "$2400.00",
            inBooks: "$2400.00",
            difference: null,
            isKnown: true,
            records: [],
            recordsTotal: 0,
            fromStart: true,
            message: "",
        };
        await mount("match-whole", {reconciled: [entry], arrival: bookArrival({balances: [whole]})});
        expect(screen.getByTestId("book-reconciled").textContent).toContain("Reconciled in the QIF file through May 31, 2025, balance $980.00.");
        const [said] = screen.getAllByTestId("book-sum").map((row) => row.textContent?.trim());
        expect(said).toMatch(/^Counting everything, reconciled or not, its balance is the same as in .*: \$2,400\.00\.$/);
    });

    it("asks about each account's own total, first, and y says it matches", async () => {
        await mount("match-1", {reconciled: [entry]});
        expect(current()).toBe("Everyday");
        expect(screen.getByTestId("book-reconciled").textContent).toContain(
            "Reconciled in the QIF file through May 31, 2025, balance $980.00. Does that match"
        );
        await press("y");
        expect(screen.getByTestId("book-reconciled").textContent).toContain("Matches your statement");
        expect(screen.getByTestId("book-reconciled").textContent).not.toContain("Does that match");
        expect(current()).toBe("Tinkering");
    });

    it("says what to do when it doesn't match, and still lets the import go on", async () => {
        await mount("match-2", {reconciled: [entry]});
        await press("n");
        expect(screen.getByTestId("book-mismatch-help").textContent).toContain("You can still import");
        expect(screen.getByTestId("book-mismatch-help").textContent).toContain("Reconcile page");
        expect(current()).toBe("Everyday");
        expect(screen.getByTestId<HTMLButtonElement>("qb-commit").disabled).toBe(false);
    });

    it("warns when the file's own statement says another figure for that day", async () => {
        const account = {...CHECKING, statement: {date: "2025-05-31", balance: "995.00"}};
        await mount("match-3", {reconciled: [entry], sources: [account]});
        expect(screen.getByTestId("book-reconciled").textContent).toContain("995.00");
    });

    it("doesn't when the two agree", async () => {
        await mount("match-4", {reconciled: [entry], sources: [{...CHECKING, statement: {date: "2025-05-31", balance: "980.00"}}]});
        expect(screen.getByTestId("book-reconciled").textContent).not.toContain("own statement");
    });
});

describe("COMPONENT BookMap: records that can't be read", () => {
    const listed = {problemCount: 3, problems: [NO_DATE, NO_AMOUNT, BEYOND]};

    it("comes first, says what leaving each out does, and takes a corrected date and amount", async () => {
        const {asked} = await mount("problems-1", listed);
        const [date, amount, beyond] = screen.getAllByTestId("qb-problem");
        expect(date.getAttribute("aria-current")).toBe("true");
        expect(date.textContent).toContain("Line 40, Everyday:");
        expect(date.textContent).toContain("Without it, Everyday will show 3.00 more than in the app it came from.");
        expect(amount.textContent).toContain("It is marked reconciled there");
        expect(beyond.textContent).toContain("read the file again");

        await press("Enter");
        expect(document.activeElement).toBe(within(date).getByLabelText("Date"));
        await type("2025-04-05");
        await fireEvent.submit(date.querySelector("form") as HTMLFormElement);
        expect(date.textContent).toContain("Dated 2025-04-05");

        await press("Enter");
        await type("about ten");
        await fireEvent.submit(amount.querySelector("form") as HTMLFormElement);
        expect(within(amount).getByRole("alert").textContent).toContain("Type a number");
        await type("-$10");
        await fireEvent.submit(amount.querySelector("form") as HTMLFormElement);
        expect(amount.textContent).toContain("Amount -10");
        await vi.waitFor(() =>
            expect(sent(asked, "/preview").fixes).toEqual([
                {id: "a-1", date: "2025-04-05"},
                {id: "b-1", amount: "-10"},
            ])
        );
        expect(screen.getByRole("heading", {name: /1 record can't be read/})).toBeDefined();
    });

    it("leaves one out with s, the rest with S, and brings one back", async () => {
        await mount("problems-2", listed);
        const [first, second, third] = screen.getAllByTestId("qb-problem");
        await press("s");
        expect(first.dataset.state).toBe("skipped");
        expect(second.getAttribute("aria-current")).toBe("true");
        await press("S");
        expect(third.dataset.state).toBe("skipped");
        expect(screen.getByRole("heading", {name: /3 records left out/})).toBeDefined();
        expect(current()).toBe("Tinkering");
        await press("g", "g", "z");
        expect(first.dataset.state).toBe("open");
    });

    it("asks for the ones the engine didn't list", async () => {
        const {asked} = await mount(
            "problems-3",
            {problemCount: 5, problems: [NO_DATE]},
            {more: {"/problems": {problemCount: 5, problems: [NO_AMOUNT, BEYOND]}}}
        );
        await fireEvent.click(screen.getByTestId("book-more-problems"));
        await vi.waitFor(() => expect(screen.getAllByTestId("qb-problem")).toHaveLength(3));
        expect(asked.some(({path}) => path.endsWith("/problems?offset=1"))).toBe(true);
        expect(screen.getByTestId("book-more-problems").textContent).toContain("2 left");
    });
});

describe("COMPONENT BookMap: reading the file again", () => {
    it("keeps the answers and the corrections, and says what changed", async () => {
        const {asked, held} = await mount("reread-1", {problemCount: 2, problems: [NO_DATE, NO_AMOUNT]});
        importStore.replaceOfferedFile(new File(["corrected"], "Household.qif"));
        await press("Enter");
        await type("2025-04-05");
        await fireEvent.submit(screen.getAllByTestId("qb-problem")[0].querySelector("form") as HTMLFormElement);
        await press("j", "j", "y");
        held.preview = bookPreview("reread-1", {sources: SOURCES, transactionCount: 10, problemCount: 1, problems: [NO_DATE]});
        await press("R");

        await vi.waitFor(() => expect(screen.getByTestId("book-reread-note").textContent).toContain("1 transaction more than before"));
        expect(asked.some(({method, path}) => method === "PUT" && path.endsWith("/reread-1"))).toBe(true);
        expect(row("Tinkering").dataset.settled).toBe("true");
        const problems = screen.getAllByTestId("qb-problem");
        expect(problems).toHaveLength(1);
        expect(problems[0].dataset.state).toBe("fixed");
        expect(sent(asked, "/preview")).toMatchObject({mapping: {Tinkering: {account: "expenses:Tinkering"}}, fixes: [{id: "a-1", date: "2025-04-05"}]});
    });

    it("asks for the file when the browser won't read the one that changed", async () => {
        await mount("reread-2");
        const changed = new File(["old"], "Household.qif");
        changed.arrayBuffer = () => Promise.reject(new DOMException("changed", "NotReadableError"));
        importStore.replaceOfferedFile(changed);
        await press("R");
        await vi.waitFor(() => expect(screen.getByTestId("book-reread-choose").textContent).toContain("Household.qif has changed since you picked it"));
        expect(screen.getByTestId("book-reread").textContent).toContain("Choose the file again");

        await fireEvent.change(screen.getByTestId("book-reread-input"), {target: {files: [new File(["new"], "Household.qif")]}});
        await vi.waitFor(() => expect(screen.getByTestId("book-reread-note").textContent).toContain("Read again."));
        expect(screen.queryByTestId("book-reread-choose")).toBeNull();
    });

    it("keeps what it had when the engine refuses the new file", async () => {
        await mount("reread-3", {}, {more: {"/qb-journal/reread-3": new Response("this isn't a QIF file", {status: 400})}});
        importStore.replaceOfferedFile(new File(["x"], "Household.qif"));
        await press("y", "R");
        await vi.waitFor(() => expect(screen.getByTestId("book-reread-error").textContent).toContain("What you had is still here."));
        expect(row("Tinkering").dataset.settled).toBe("true");
    });
});

describe("COMPONENT BookMap: after Import", () => {
    it("says once that a refused import wrote nothing", async () => {
        const why = "Your journal says assets:bank holds $5.00 on 2026-01-12, and with these entries it would hold $4.00, so nothing was imported.";
        const refused = new Response(why, {status: 400});
        await mount("refused-1", {}, {commit: refused});
        await press("y", "mod+Enter");
        const shown = await screen.findByTestId("qb-commit-error");
        expect(shown.textContent?.replace(/\s+/g, " ").trim()).toBe(`${why} Your answers are still here.`);
    });

    it("keeps every answer when the import fails", async () => {
        await mount("fail-1", {}, {commit: new Response("the disk is full", {status: 500})});
        await press("y", "mod+Enter");
        await vi.waitFor(() => expect(screen.getByTestId("qb-commit-error").textContent).toContain("Nothing was imported."));
        expect(row("Tinkering").dataset.settled).toBe("true");
        expect(qbJournalStore.answers).toEqual({Tinkering: {account: "expenses:Tinkering"}});
    });

    it("says everything arrived, with each account's balance to compare", async () => {
        const commit = bookCommit({
            arrival: bookArrival(),
            balances: [
                {names: ["Everyday"], account: "assets:bank:everyday", balance: "$1,200.00", cashOnly: false},
                {names: ["Fund", "Old Fund"], account: "assets:fund", balance: "$50.00", cashOnly: true},
                {names: ["Visa"], account: "liabilities:cards:visa", balance: "$29885.00", cashOnly: false},
                {names: ["Store Card"], account: "liabilities:cards:store", balance: "$-40.00", cashOnly: false},
            ],
        });
        const cards = ["Visa", "Store Card"].map((name) => bookSource(name, {role: "account", kind: "credit-card", group: "accounts"}));
        await mount("done-1", {arrival: bookArrival(), sources: [...SOURCES, ...cards]}, {commit});
        expect(screen.getByTestId("arrival-headline").textContent).toContain("Everything in the file will arrive");
        await press("mod+Enter");
        const result = await screen.findByTestId("qb-result");
        expect(document.activeElement).toBe(screen.getByTestId("qb-imported"));
        expect(screen.getByTestId("qb-imported").textContent).toContain("Imported 9 transactions");
        expect(within(result).getByTestId("arrival-headline").textContent).toContain("Everything arrived");
        const parts = within(result).getAllByTestId("arrival-row");
        expect(parts.map((part) => part.dataset.part)).toEqual(["transaction", "note", "check-number"]);
        expect(within(result).getByRole("heading", {name: "Compare with Quicken, or the app it came from"})).toBeDefined();
        const balances = within(result).getAllByTestId("book-balance");
        expect(balances[0].textContent).toContain("$1,200.00");
        expect(balances[1].textContent).toContain("Fund + Old Fund");
        // In the words the names above used.
        expect(balances[2].textContent).toContain("$29,885.00 in credit");
        expect(balances[3].textContent).toContain("you owe $40.00");
        expect(result.textContent).toContain("compare with their sum");

        await fireEvent.click(screen.getByTestId("book-back"));
        expect(screen.getByTestId("qb-journal-panel")).toBeTruthy();
    });

    it("names the line of each thing that didn't arrive, before and after", async () => {
        const lost = bookArrival({
            notes: {inFile: 4, inBooks: 3, joined: 0, skipped: 0, missing: 1},
            missing: [{part: "note", line: 71, text: "spare key with Ines", date: "1/2/25", payee: "Copper Fox Tools", earlier: false}],
            missingTotal: 1,
        });
        await mount("lost-1", {arrival: lost}, {commit: bookCommit({arrival: lost})});
        expect(screen.getByTestId("arrival-headline").textContent).toContain("1 thing in the file won't arrive");
        expect(screen.getByTestId("arrival-missing").textContent).toContain("Line 71");
        expect(screen.getByTestId("arrival-missing").textContent).toContain("Note: spare key with Ines");
        await press("mod+Enter");
        const result = await screen.findByTestId("qb-result");
        expect(within(result).getByTestId("arrival-headline").textContent).toContain("1 thing didn't arrive");
        expect(within(result).getByTestId("arrival-missing").textContent).toContain("Line 71");
    });

    it("says which account won't have the balance it has in the app, and why", async () => {
        const message =
            "Everyday will show $1200.00 less than in the app it came from. 1 transfer is in it twice, because its two halves are more than two weeks apart.";
        const same = {
            account: "",
            inFile: "$5.00",
            inBooks: "$5.00",
            difference: null,
            isKnown: true,
            records: [],
            recordsTotal: 0,
            fromStart: true,
            message: "",
        };
        const off = {
            ...same,
            names: ["Everyday"],
            account: "assets:bank:everyday",
            inFile: "$2400.00",
            inBooks: "$1200.00",
            difference: "$-1200.00",
            isKnown: false,
            records: [{line: 88, date: "1/7'25", payee: "Transfer", amount: "$-1200.00", why: "twice"}],
            recordsTotal: 1,
            message,
        };
        const balances = [off, {...same, names: ["Penny Jar"], account: "assets:Penny Jar"}];
        await mount("balance-1", {arrival: bookArrival({balances})});
        expect(screen.getByTestId("arrival-headline").textContent).toContain("1 account won't have the balance it has in the app");
        const [listed, ...others] = screen.getAllByTestId("arrival-balance");
        expect(others).toEqual([]);
        expect(listed.textContent).toContain("Everyday will show $1,200.00 less than in the app it came from.");
        expect(within(listed).getByTestId("arrival-odd").textContent).toContain("Line 88");
        const said = screen.getAllByTestId("book-sum").map((row) => row.textContent?.trim());
        expect(said).toContain(message.replace("1200", "1,200"));
        expect(said.some((words) => words?.startsWith("Its balance is the same as in"))).toBe(true);
    });

    it("tells apart what entries from an earlier import lack", async () => {
        const earlier = bookArrival({
            missing: [{part: "note", line: 71, text: "spare key", date: "1/2/25", payee: "Copper Fox Tools", earlier: true}],
            missingTotal: 1,
            missingEarlier: 1,
        });
        await mount("earlier-1", {arrival: earlier});
        expect(screen.getByTestId("arrival-headline").textContent).toContain("Everything in the file will arrive");
        expect(screen.getByTestId("arrival-earlier").textContent).toContain(
            "1 detail in the file isn't in entries you imported before. Those entries stay as they are."
        );
    });

    it("lists what was left out, all of it when it is saved", async () => {
        const {asked} = await mount("left-1", {problemCount: 1, problems: [NO_DATE]}, {commit: bookCommit({problemCount: 1, problems: [NO_DATE]})});
        await press("mod+Enter");
        const result = await screen.findByTestId("qb-result");
        expect(within(result).getByTestId("qb-problem").textContent).toContain('Line 40, Everyday: "someday" isn\'t a date');
        const copied = vi.fn(() => Promise.resolve());
        vi.stubGlobal("navigator", {...navigator, clipboard: {writeText: copied}});
        await fireEvent.click(within(result).getByText("Copy them"));
        await vi.waitFor(() => expect(copied).toHaveBeenCalledWith('Line 40, Everyday: "someday" isn\'t a date\nDsomeday\nT-3.00\n'));
        expect(asked.some(({path}) => path.endsWith("/problems?offset=0"))).toBe(true);
    });
});

describe("COMPONENT BookMap: on a phone", () => {
    it("has a button to touch for every answer", async () => {
        await mount("touch-1", {problemCount: 1, problems: [NO_DATE]});

        await fireEvent.click(screen.getByTestId("book-skip"));
        await fireEvent.click(within(row("Tinkering")).getByTestId("book-accept"));
        await fireEvent.click(within(row("Penny Jar")).getByTestId("book-kind"));
        await fireEvent.click(within(screen.getByTestId("kind-picker")).getByText("Loan or debt"));
        await vi.waitFor(() => expect(row("Penny Jar").dataset.settled).toBe("true"));
        await fireEvent.click(within(row("Penny Jar")).getByTestId("book-undo"));
        expect(row("Penny Jar").dataset.settled).toBe("false");
        await fireEvent.click(within(row("Penny Jar")).getByTestId("book-account"));
        expect(document.activeElement).toBe(screen.getByRole("combobox", {name: "Account for Penny Jar"}));
        // The narrow row's second line has the count beside the total, which a wide one gives a column of its own.
        expect(within(row("Penny Jar")).getByTestId("book-total").textContent).toContain("3 entries");
    });
});
