// The grouped income statement, mounted.
//
// The row-model tests can prove `isDisplayModel` returns seven rows for a
// collapsed section and still say nothing about whether the screen renders them,
// whether the disclosure is wired to anything, whether a subtotal ended up
// INSIDE the box it is supposed to sit between, or whether pressing `j` reaches
// a row that exists.
//
// jsdom has no layout engine, so nothing here asks how anything LOOKS. It asks
// what is in the document, which element contains which, what `aria-expanded`
// says, and what Enter dispatches.

import {readFileSync} from "node:fs";
import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {decodeIncomeStatementReport} from "#lib/api/nativeDecode.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {
    BUDGETED_INCOME_STATEMENT,
    GROUPED_INCOME_STATEMENT,
    MULTI_STEP_INCOME_STATEMENT,
    OUTLINED_INCOME_STATEMENT,
    UNCOMPARED_INCOME_STATEMENT,
} from "#lib/testing/incomeStatementFixture.js";
import {expectSharedGrid} from "#lib/testing/statementGrid.js";
import IncomeStatementView from "./IncomeStatementView.svelte";

// The drill-down navigates, and a router is neither available nor the subject
// here — what matters is that Enter on an account row asks for THAT account.
const openFromReport = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("#lib/journal/openJournal.js", () => ({openFromReport}));

const STYLES: ReadonlyMap<string, AmountStyle> = new Map<string, AmountStyle>([
    ["$", {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]}],
]);

const REPORT = decodeIncomeStatementReport(GROUPED_INCOME_STATEMENT);
const MULTI = decodeIncomeStatementReport(MULTI_STEP_INCOME_STATEMENT);
const UNCOMPARED = decodeIncomeStatementReport(UNCOMPARED_INCOME_STATEMENT);
/**
 * The engine's own interval-mode bytes: `?from=2026-01-01&to=2026-07-08&interval=monthly&compare=none`.
 * Read relative to `web/` (vitest's cwd): under jsdom `import.meta.url` is not a
 * `file:` URL, so the node-project trick of resolving against it cannot work here.
 */
const MONTHLY = decodeIncomeStatementReport(JSON.parse(readFileSync("../fixtures/native/v1/incomestatement-grouped-monthly.json", "utf8")));

const mount = (report = REPORT) => render(IncomeStatementView, {report, styles: STYLES});

/** Press a key the way the app's window listener would. */
async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

/** The disclosure button for a group, by its visible name. */
const disclosure = (name: string): HTMLElement => screen.getByRole("button", {name});

beforeEach(() => {
    openFromReport.mockClear();
});

afterEach(() => {
    keymap.reset();
});

describe("COMPONENT IncomeStatementView", () => {
    it("renders one box per section and nothing for the sections the engine omitted", () => {
        mount();

        expect(screen.getByTestId("is-section-revenue")).toBeDefined();
        expect(screen.getByTestId("is-section-opex")).toBeDefined();
        // The adaptive shape: an untagged personal journal gets two boxes, not
        // seven with five reading zero.
        for (const kind of ["cogs", "depreciation", "interest", "tax", "other"]) {
            expect(screen.queryByTestId(`is-section-${kind}`)).toBeNull();
        }
        expect(screen.getByRole("heading", {name: "Revenue"})).toBeDefined();
        expect(screen.getByRole("heading", {name: "Expenses"})).toBeDefined();
    });

    it("puts each box's total in a real tfoot row, once", () => {
        mount();
        const foot = screen.getByTestId("is-section-revenue").querySelector("tfoot");

        expect(foot).not.toBeNull();
        expect(foot?.textContent).toContain("Total Revenue");
        expect(foot?.textContent).toContain("$34,010.00");
        // The duplicate-total complaint: $34,010.00 must appear ONCE in this box,
        // in its footer — not also as an `income` roll-up row above its children.
        const box = screen.getByTestId("is-section-revenue");
        expect(box.textContent?.match(/\$34,010\.00/g)).toHaveLength(1);
    });

    it("shows the range it covers and the window it compares against", () => {
        mount();
        const panel = screen.getByTestId("income-statement");

        expect(panel.textContent).toContain("Market value in $");
        expect(panel.textContent).toContain("2026-01-01 to 2026-07-08");
        expect(panel.textContent).toContain("2025-06-26 to 2025-12-31");
    });

    describe("groups are collapsed by default", () => {
        it("shows the group headings and none of their accounts", () => {
            const {container} = mount();

            expect(screen.getByText("Food")).toBeDefined();
            expect(screen.queryByText("groceries")).toBeNull();
            // `data-account` marks account rows specifically; there should be none.
            expect(container.querySelectorAll("[data-account]")).toHaveLength(0);
        });

        it("still shows every group subtotal, so a collapsed statement is a complete one", () => {
            mount();
            const expenses = screen.getByTestId("is-section-opex");

            expect(expenses.textContent).toContain("$3,500.00"); // Depreciation
            expect(expenses.textContent).toContain("$1,654.38"); // Food
            expect(expenses.textContent).toContain("$13,125.00"); // Housing
            expect(expenses.textContent).toContain("$28,824.79"); // the section total
        });

        it("reports its state through aria-expanded", () => {
            mount();
            expect(disclosure("Food").getAttribute("aria-expanded")).toBe("false");
        });
    });

    describe("expanding a group", () => {
        it("reveals its outline rows by label, each tagged with and hovering its full account path", async () => {
            const {container} = mount();
            disclosure("Food").click();
            await tick();

            const rows = [...container.querySelectorAll("[data-account]")];
            expect(rows.map((el) => el.getAttribute("data-account"))).toEqual(["expenses:food:groceries", "expenses:food:restaurants"]);
            expect(rows.map((el) => el.querySelector("th span")?.textContent?.trim())).toEqual(["Groceries", "Restaurants"]);
            expect(rows.map((el) => el.querySelector("th span")?.getAttribute("title"))).toEqual(["expenses:food:groceries", "expenses:food:restaurants"]);
            expect(disclosure("Food").getAttribute("aria-expanded")).toBe("true");
        });

        it("prints a lone child as one row, with no heading over it", async () => {
            const {container} = mount();
            disclosure("Housing").click();
            await tick();

            expect(container.querySelector('[data-account="expenses:housing:rent"]')).not.toBeNull();
            expect(container.querySelector('[data-account="expenses:housing"]')).toBeNull();
        });

        it("indents by level and prints a heading's label with empty figure cells", async () => {
            const {container} = mount(decodeIncomeStatementReport(OUTLINED_INCOME_STATEMENT));
            disclosure("Travel").click();
            await tick();

            const rows = [...container.querySelectorAll('[data-account^="expenses:travel"]')];
            const label = (el: Element) => el.querySelector("th span") as HTMLElement | null;
            expect(rows.map((el) => label(el)?.textContent?.trim())).toEqual(["Flights", "Lodging", "Lodging (other)", "Hotels"]);
            expect(rows.map((el) => label(el)?.style.paddingLeft)).toEqual(["1rem", "1rem", "2rem", "2rem"]);
            // The heading: its label, then the same number of cells as its
            // neighbours, all empty — the group's Total already counts its subtree.
            const heading = rows[1];
            expect(label(heading)?.getAttribute("title")).toBe("expenses:travel:lodging");
            expect([...heading.querySelectorAll("td")].map((td) => td.textContent?.trim())).toEqual([""]);
            expect(rows[3].querySelector("td")?.textContent).toContain("200.00");
        });

        it("puts an italic Budget column after Amount, a Total row under a budgeted heading, and the footnote", async () => {
            const {container} = mount(decodeIncomeStatementReport(BUDGETED_INCOME_STATEMENT));
            const opex = screen.getByTestId("is-section-opex");
            expect([...opex.querySelectorAll("thead tr:last-child th")].map((th) => th.textContent?.trim()).slice(1)).toEqual(["Amount", "Budget"]);
            disclosure("Travel").click();
            await tick();

            const travel = [...container.querySelectorAll('[data-account^="expenses:travel"]')];
            expect(travel.map((el) => el.querySelector("th span")?.textContent?.trim())).toEqual([
                "Flights",
                "Lodging",
                "Lodging (other)",
                "Hotels",
                "Total Lodging",
            ]);
            const budget = (el: Element) => el.querySelector("[data-column='budget']");
            expect(budget(travel[0])?.textContent).toContain("500.00");
            expect(budget(travel[0])?.classList.contains("italic")).toBe(true);
            expect(travel[4].classList.contains("border-t")).toBe(true);
            expect(budget(travel[4])?.textContent).toContain("300.00");
            // The heading's cells stay blank, one per column.
            expect([...travel[1].querySelectorAll("td")].map((td) => td.textContent?.trim())).toEqual([""]);
            expect(screen.getByTestId("is-budget-footnotes").textContent).toContain("Budget for People spans groups: shown in section total only.");
            expect(screen.getByTestId("is-net-income-budget").textContent).toContain("1,000.00");
        });

        it("keeps the rows clear of the sticky chrome the cursor scrolls them under", async () => {
            const {container} = mount();
            disclosure("Food").click();
            await tick();

            // `scroll-mt-10` is what makes `scrollIntoView({block: "nearest"})`
            // land below the pinned header rather than underneath it. jsdom
            // cannot see the effect, only that the contract is still declared.
            expect(container.querySelector('[data-account="expenses:food:groceries"]')?.classList.contains("scroll-mt-10")).toBe(true);
        });

        it("leaves its neighbours closed", async () => {
            const {container} = mount();
            disclosure("Food").click();
            await tick();

            expect(disclosure("Taxes").getAttribute("aria-expanded")).toBe("false");
            expect(container.querySelector('[data-account="expenses:taxes:federal"]')).toBeNull();
        });

        it("collapses again on a second click", async () => {
            const {container} = mount();
            disclosure("Food").click();
            await tick();
            disclosure("Food").click();
            await tick();

            expect(container.querySelectorAll("[data-account]")).toHaveLength(0);
        });
    });

    describe("the comparison and percentage columns", () => {
        it("shows the prior figure beside the current one", () => {
            mount();
            const revenue = screen.getByTestId("is-section-revenue");

            expect(revenue.textContent).toContain("$34,010.00"); // current
            expect(revenue.textContent).toContain("$39,397.50"); // prior
        });

        it("prints each line's % change against the prior period to one decimal", () => {
            mount();

            expect(screen.getAllByRole("columnheader", {name: "% change"}).length).toBeGreaterThan(0);
            expect(screen.queryByText("% of revenue")).toBeNull();
            // (28,824.79 − 28,994.53) / 28,994.53 = −0.585% → "-0.6%".
            expect(screen.getByTestId("is-section-opex").textContent).toContain("-0.6%");
            expect(screen.getByTestId("is-section-revenue").textContent).toContain("-13.7%"); // against $39,397.50
            // +6.986% → "7.0%", not "7%": the trailing zero says the column has a
            // decimal place, which is what makes -0.6% and 13.7% read as a column.
            expect(screen.getByTestId("is-section-opex").textContent).toContain("7.0%");
        });

        it("drops the prior column entirely when the report is not comparing", () => {
            mount(UNCOMPARED);

            // A blank column headed "Prior" would read as "the prior period was
            // zero" rather than as "there is no prior period".
            expect(screen.queryByRole("columnheader", {name: "Prior"})).toBeNull();
            expect(screen.queryByTestId("is-net-income-prior")).toBeNull();
            // …and so is the % change, which has nothing to change FROM.
            expect(screen.queryByRole("columnheader", {name: "% change"})).toBeNull();
            expect(screen.queryByTestId("is-net-income-pct")).toBeNull();
            expect(screen.getByTestId("income-statement").textContent).not.toContain("$39,397.50");
            // …and the current figures are untouched by its absence.
            expect(screen.getByTestId("is-section-revenue").textContent).toContain("$34,010.00");
        });

        it("shows — for a line with nothing in the prior period to change from", () => {
            mount();
            // `expenses:unknown` has no activity in the prior window. Not 0%,
            // not ∞, not NaN: growth from nothing has no ratio.
            const unknown = [...screen.getByTestId("is-section-opex").querySelectorAll("tr")].find((tr) => tr.textContent?.includes("Unknown"));
            expect(unknown?.querySelector("[data-column='pct']")?.textContent?.trim()).toBe("—");
        });
    });

    describe("the ladder", () => {
        it("prints no rungs at all in simple form", () => {
            mount();
            for (const kind of ["grossProfit", "ebitda", "operatingIncome", "pretaxIncome"]) {
                expect(screen.queryByTestId(`is-subtotal-${kind}`)).toBeNull();
            }
        });

        it("renders every rung of a multi-step statement", () => {
            mount(MULTI);

            expect(screen.getByTestId("is-subtotal-grossProfit").textContent).toContain("Gross profit");
            expect(screen.getByTestId("is-subtotal-grossProfit").textContent).toContain("$517,400.00");
            expect(screen.getByTestId("is-subtotal-ebitda").textContent).toContain("EBITDA");
            expect(screen.getByTestId("is-subtotal-operatingIncome").textContent).toContain("Operating income");
            expect(screen.getByTestId("is-subtotal-pretaxIncome").textContent).toContain("Income before taxes");
        });

        it("puts each rung BETWEEN the boxes, never inside one", () => {
            mount(MULTI);
            const grossProfit = screen.getByTestId("is-subtotal-grossProfit");

            // A subtotal spans everything printed above it, so rendering it inside
            // a box would claim it belonged to that box alone.
            for (const kind of ["revenue", "cogs", "opex", "depreciation", "interest", "tax", "other"]) {
                expect(screen.getByTestId(`is-section-${kind}`).contains(grossProfit)).toBe(false);
            }
        });

        it("orders EBITDA above D&A and Operating income below it", () => {
            const {container} = mount(MULTI);
            const order = [...container.querySelectorAll("[data-testid^='is-section-'],[data-testid^='is-subtotal-']")].map((el) =>
                el.getAttribute("data-testid")
            );

            // Each rung is then a running total of everything above it — no line
            // is ever the sum of things both above and below it.
            expect(order).toEqual([
                "is-section-revenue",
                "is-section-cogs",
                "is-subtotal-grossProfit",
                "is-section-opex",
                "is-subtotal-ebitda",
                "is-section-depreciation",
                "is-subtotal-operatingIncome",
                "is-section-other",
                "is-section-interest",
                "is-subtotal-pretaxIncome",
                "is-section-tax",
            ]);
        });

        it("lets the `other` box print its negative net, flagged for the caller to paint", () => {
            mount(MULTI);
            const other = screen.getByTestId("is-section-other");

            expect(other.textContent).toContain("$-15,000.00");
            expect(other.querySelector("tfoot .text-error-text")).not.toBeNull();
        });

        it("uses ONE minus character for the amount and the percentage on the same row", () => {
            // A swing from a $1,000.00 profit to a $500.00 loss: `$-500.00 … -150.0%`.
            const usd = (m: bigint) => new Map([["$", {m, p: 2}]]);
            mount({...REPORT, netIncome: {current: usd(-50000n), prior: usd(100000n)}});
            // The figures alone: the panel's label legitimately reads "revenue − expenses".
            const line = screen.getByTestId("is-net-income-pct").parentElement?.textContent ?? "";

            // `formatDec` writes money with an ASCII hyphen, so a typographic
            // U+2212 on the percentage put two different minus signs an inch
            // apart in one line.
            expect(line).toContain("$-500.00");
            expect(line).toContain("-150.0%");
            expect(line).not.toContain("−");
        });
    });

    describe("keyboard", () => {
        it("moves the cursor onto the first group row, which exists before anything is expanded", async () => {
            const {container} = mount();
            await press("j");

            // The whole reason group headings are cursorable: with everything
            // collapsed there is no account row for `j` to land on, and a cursor
            // that does nothing on a freshly-loaded report is a broken cursor.
            const current = container.querySelector("[aria-current='true']");
            expect(current?.textContent).toContain("Dividends"); // groups sort by name
        });

        it("expands the cursored group on Enter", async () => {
            const {container} = mount();
            await press("j");
            await press("Enter");

            expect(container.querySelector('[data-account="income:dividends"]')).not.toBeNull();
            expect(openFromReport).not.toHaveBeenCalled();
        });

        it("drills the cursored account into the journal, narrowed to the report's own range", async () => {
            mount();
            await press("j");
            await press("Enter"); // expand Dividends, the first group by name
            await press("j"); // onto income:dividends
            await press("Enter");

            // The range, not `preset: "all"`: unlike the balance sheet's as-of
            // date, a P&L's window IS the report, so widening the drill-down would
            // show postings that are not in the number that was clicked.
            expect(openFromReport).toHaveBeenCalledWith({accounts: ["income:dividends"], from: "2026-01-01", to: "2026-07-08"});
        });

        it("never lands on a subtotal, which has nothing to do on Enter", async () => {
            const {container} = mount(MULTI);
            for (let i = 0; i < 40; i += 1) await press("j");

            expect(container.querySelector("[aria-current='true']")?.textContent).not.toContain("Gross profit");
            expect(screen.getByTestId("is-subtotal-grossProfit").querySelector("[aria-current='true']")).toBeNull();
        });

        it("walks to the last row with G and back to the first with gg", async () => {
            const {container} = mount();
            await press("G");
            expect(container.querySelector("[aria-current='true']")?.textContent).toContain("Utilities");

            await press("g");
            await press("g");
            expect(container.querySelector("[aria-current='true']")?.textContent).toContain("Dividends");
        });

        it("clears the cursor on Escape", async () => {
            const {container} = mount();
            await press("j");
            await press("Escape");

            expect(container.querySelector("[aria-current='true']")).toBeNull();
        });
    });

    describe("the bottom line", () => {
        it("shows net income prominently, with its prior figure and its margin", () => {
            mount();
            const box = screen.getByTestId("is-net-income");

            expect(box.textContent).toContain("Net income");
            expect(box.textContent).toContain("$5,185.21");
            expect(box.textContent).toContain("$10,402.97"); // the prior period's
            expect(box.textContent).toContain("-50.2%"); // its change
        });

        // REGRESSION: this panel rendered prior BEFORE current, so it read
        // "$10,402.97  $5,185.21" — inviting anyone who had just read the
        // Amount / Prior / % headers above to take net income as $10,402.97 when
        // the period earned $5,185.21. `toContain` above cannot see order, and
        // this is the one place on the page with no column header to disambiguate,
        // so pin the sequence — and pin it against the workbook's order too, since
        // `setIsAmounts` writes current into Amount and prior into Prior.
        it("orders the bottom line current-then-prior, like the columns and the export", () => {
            mount();
            const text = screen.getByTestId("is-net-income").textContent ?? "";

            expect(text.indexOf("$5,185.21")).toBeLessThan(text.indexOf("$10,402.97"));
            expect(text.indexOf("$10,402.97")).toBeLessThan(text.indexOf("-50.2%"));
        });

        it("restates nothing the boxes already showed", () => {
            mount(MULTI);

            // A condensed "Total Revenue / Less: Cost of revenue / …" table used
            // to sit here. Every one of those figures is already in a box footer
            // directly above, and every intermediate one is already a rung of the
            // ladder, so the block was seven duplicated totals — the exact
            // complaint this redesign exists to fix, one panel further down.
            expect(screen.queryByTestId("is-summary")).toBeNull();
            expect(screen.queryByText("Less: Cost of revenue")).toBeNull();
            expect(screen.queryByText("Less: Operating expenses")).toBeNull();

            // Each section total therefore appears exactly ONCE on the page, in
            // its own box's footer.
            const bodyText = screen.getByTestId("income-statement").textContent ?? "";
            expect(bodyText.match(/\$356,500\.00/g)).toHaveLength(1);
            expect(bodyText.match(/\$102,600\.00/g)).toHaveLength(1);
        });

        it("is the one figure on the page that is not already in a box or on the ladder", () => {
            mount(MULTI);
            const bodyText = screen.getByTestId("income-statement").textContent ?? "";

            expect(bodyText.match(/\$86,500\.00/g)).toHaveLength(1);
            expect(screen.getByTestId("is-net-income").textContent).toContain("$86,500.00");
            // MULTI does not compare, so the panel has no change to state.
            expect(screen.queryByTestId("is-net-income-pct")).toBeNull();
        });

        it("shows a loss as a negative, flagged for the caller to paint", () => {
            const loss = {...REPORT, netIncome: {current: new Map([["$", {m: -50000n, p: 2}]]), prior: new Map()}};
            mount(loss);

            expect(screen.getByTestId("is-net-income").textContent).toContain("$-500.00");
            expect(screen.getByTestId("is-net-income").querySelector(".text-error-text")).not.toBeNull();
        });
    });

    // Interval ≠ Total is one column per bucket and a Total, with no
    // prior and no percentage — over the engine's own monthly bytes.
    describe("interval mode", () => {
        const MONTHS = ["Jan 2026", "Feb 2026", "Mar 2026", "Apr 2026", "May 2026", "Jun 2026", "Jul 2026"];
        const heads = (testid: string): string[] =>
            [...screen.getByTestId(testid).querySelectorAll("thead th")].map((th) => th.textContent?.trim() ?? "").filter((text) => !text.endsWith("line"));

        it("heads every box with one column per bucket and a Total, last", () => {
            mount(MONTHLY);
            expect(heads("is-section-revenue")).toEqual([...MONTHS, "Total"]);
            expect(heads("is-section-opex")).toEqual([...MONTHS, "Total"]);
        });

        it("draws no Prior and no % change column", () => {
            mount(MONTHLY);
            expect(screen.queryByRole("columnheader", {name: "Prior"})).toBeNull();
            expect(screen.queryByRole("columnheader", {name: "% change"})).toBeNull();
            expect(screen.queryByRole("columnheader", {name: "Amount"})).toBeNull();
            expect(screen.getByTestId("income-statement").querySelector("[data-column='pct']")).toBeNull();
        });

        it("gives every line a cell per bucket plus its Total", () => {
            mount(MONTHLY);
            const rows = [...screen.getByTestId("is-section-opex").querySelectorAll("tbody tr, tfoot tr")];
            expect(rows.length).toBeGreaterThan(0);
            expect(rows.every((tr) => tr.querySelectorAll("td").length === MONTHS.length + 1)).toBe(true);
        });

        it("labels each bucket with the dates it actually covers", () => {
            mount(MONTHLY);
            const july = [...screen.getByTestId("is-section-revenue").querySelectorAll("thead th")].find((th) => th.textContent?.trim() === "Jul 2026");
            // The last month stops at the report's `to`.
            expect(july?.getAttribute("title")).toBe("2026-07-01 to 2026-07-08");
        });

        it("prints net income per bucket under the same columns, its Total last", () => {
            mount(MONTHLY);
            const net = screen.getByTestId("is-net-income");
            expect([...net.querySelectorAll("thead th")].map((th) => th.textContent?.trim()).slice(1)).toEqual([...MONTHS, "Total"]);
            expect(net.querySelector("[data-column='total']")?.textContent).toContain("$5,187.50");
            expect(net.querySelectorAll("tbody td")).toHaveLength(MONTHS.length + 1);
        });

        // The reported bug: a ladder line was a bare one-row table under the
        // browser's auto layout, so once the months overflowed its figures sat
        // wherever its own label width put them, under no heading at all.
        describe("ladder lines in interval mode", () => {
            // The engine's monthly bytes, given a multi-step ladder after the
            // first box: the layout, not the arithmetic, is under test.
            const LADDERED = {
                ...MONTHLY,
                sections: MONTHLY.sections.map((section, at) =>
                    at === 0
                        ? {
                              ...section,
                              trailing: [
                                  {kind: "grossProfit" as const, label: "Gross profit", total: section.total, budget: null},
                                  {kind: "operatingIncome" as const, label: "Operating income", total: section.total, budget: null},
                              ],
                          }
                        : section
                ),
            };
            const blocks = (): Element[] => [
                ...screen
                    .getByTestId("is-scroller")
                    .querySelectorAll("[data-testid^='is-section-'],[data-testid^='is-subtotal-'],[data-testid='is-net-income']"),
            ];

            it("puts every box, ladder line and net income on one column template, each with its own headings", () => {
                render(IncomeStatementView, {report: LADDERED, styles: STYLES});
                expect(blocks().map((block) => block.getAttribute("data-testid"))).toEqual([
                    "is-section-revenue",
                    "is-subtotal-grossProfit",
                    "is-subtotal-operatingIncome",
                    "is-section-opex",
                    "is-net-income",
                ]);
                expectSharedGrid(blocks(), MONTHS.length + 1, false);
                for (const kind of ["grossProfit", "operatingIncome"]) {
                    expect(heads(`is-subtotal-${kind}`)).toEqual([...MONTHS, "Total"]);
                }
                // One sideways scroller for the stack, not one per box.
                expect(screen.getByTestId("is-scroller").classList.contains("overflow-x-auto")).toBe(true);
                expect(screen.getByTestId("is-section-revenue").classList.contains("overflow-x-auto")).toBe(false);
            });

            it("carries the Actual/Projected band onto every ladder line on the Projections tab", () => {
                render(IncomeStatementView, {report: LADDERED, styles: STYLES, projectedFrom: 4});
                expectSharedGrid(blocks(), MONTHS.length + 1, true);
                expect(screen.getByTestId("is-subtotal-grossProfit").querySelector("[data-testid='projected-label']")?.textContent).toBe("Projected");
            });

            it("leaves Interval = Total unchanged: auto layout, no headings on a ladder line", () => {
                mount(MULTI);
                expect(screen.getByTestId("income-statement").querySelector("colgroup")).toBeNull();
                expect(screen.getByTestId("is-subtotal-grossProfit").querySelector("thead")).toBeNull();
                expect(screen.getByTestId("is-scroller").className).toBe("contents");
            });
        });
    });
});
