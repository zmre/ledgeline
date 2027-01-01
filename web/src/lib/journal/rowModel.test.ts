import {describe, expect, it} from "vitest";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import type {Amount, AmountStyle, ISODate, Posting, Transaction, TxnStatus} from "#lib/domain/types.js";
import {autoSale} from "#lib/testing/autoRow.js";
import {
    accountFlow,
    accountsText,
    categoryOf,
    transferFlow,
    effectiveColumns,
    requestedRowsMode,
    footerNoun,
    cardDate,
    centerOffset,
    computeWindow,
    csvNote,
    displayTotal,
    expandedWithin,
    formatTotals,
    halfPageRows,
    listGeometry,
    nearestOffset,
    nextStatus,
    periodLabel,
    slotAt,
    slotOf,
    txnComments,
    txnFlowAmounts,
} from "./rowModel";

const usdStyle: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const eurStyle: AmountStyle = {side: "R", spaced: true, precision: 2, decimalPoint: ",", digitGroups: null};

const usd = (cents: number): Amount => ({commodity: "$", qty: dec(cents, 2), style: usdStyle});
const eur = (cents: number): Amount => ({commodity: "EUR", qty: dec(cents, 2), style: eurStyle});

interface PostingSpec {
    account: string;
    amounts: Amount[];
    comment?: string;
}

interface TxnSpec {
    description?: string;
    status?: TxnStatus;
    comment?: string;
}

function txn(index: number, date: ISODate, postings: PostingSpec[], spec: TxnSpec = {}): Transaction {
    const full: Posting[] = postings.map((p) => ({account: p.account, amounts: p.amounts, status: "unmarked", comment: p.comment ?? "", tags: []}));
    const description = spec.description ?? `txn ${index}`;
    return {
        index,
        date,
        status: spec.status ?? "unmarked",
        description,
        code: "",
        comment: spec.comment ?? "",
        tags: [],
        postings: full,
    };
}

const groceries = txn(
    1,
    "2026-07-03",
    [
        {account: "expenses:food:groceries", amounts: [usd(5624)]},
        {account: "liabilities:cc:visa", amounts: [usd(-5624)]},
    ],
    {description: "Safeway | weekly groceries"}
);
const paycheck = txn(
    3,
    "2026-06-30",
    [
        {account: "assets:bank:checking", amounts: [usd(320000)]},
        {account: "assets:retirement:401k", amounts: [usd(40000)]},
        {account: "income:salary", amounts: [usd(-360000)]},
    ],
    {description: "Acme Corp | paycheck"}
);

describe("UNIT rowModel", () => {
    describe("accountFlow", () => {
        it("renders source → dest for a simple 2-posting txn", () => {
            expect(accountFlow(groceries)).toEqual({kind: "flow", source: "liabilities:cc:visa", dest: "expenses:food:groceries"});
        });

        it("degrades to a plain account list for N-way splits (>2 distinct sides)", () => {
            expect(accountFlow(paycheck)).toEqual({kind: "list", accounts: ["assets:bank:checking", "assets:retirement:401k", "income:salary"]});
        });

        it("still arrows a multi-commodity exchange with one source and one destination", () => {
            const fx = txn(10, "2026-07-05", [
                {account: "assets:cash:usd", amounts: [usd(-10000)]},
                {account: "assets:cash:eur", amounts: [eur(9000)]},
            ]);
            expect(accountFlow(fx)).toEqual({kind: "flow", source: "assets:cash:usd", dest: "assets:cash:eur"});
        });

        it("degrades when a posting's commodities disagree in sign", () => {
            const mixed = txn(11, "2026-07-05", [
                {account: "assets:broker", amounts: [usd(-10000), eur(9000)]},
                {account: "expenses:fees", amounts: [usd(10000), eur(-9000)]},
            ]);
            expect(accountFlow(mixed).kind).toBe("list");
        });

        it("ignores zero-net postings when picking sides and dedupes repeated accounts", () => {
            const zeroed = txn(12, "2026-07-06", [
                {account: "expenses:food", amounts: [usd(500)]},
                {account: "expenses:food", amounts: [usd(700)]},
                {account: "assets:cash", amounts: [usd(-1200)]},
                {account: "equity:rounding", amounts: []},
            ]);
            expect(accountFlow(zeroed)).toEqual({kind: "flow", source: "assets:cash", dest: "expenses:food"});
        });
    });

    describe("accountFlow in one account's register", () => {
        const CHECKING = "assets:bank:checking";
        const others = (accounts: string[], way: "to" | "from") => ({kind: "others", accounts, way});
        const entry = (...postings: [string, Amount][]) =>
            txn(
                1,
                "2026-07-01",
                postings.map(([account, amount]) => ({account, amounts: [amount]}))
            );

        it("leaves the account out, and says which way the money went", () => {
            expect(accountFlow(entry(["expenses:food", usd(500)], [CHECKING, usd(-500)]), CHECKING)).toEqual(others(["expenses:food"], "to"));
            expect(accountFlow(entry([CHECKING, usd(500)], ["income:salary", usd(-500)]), CHECKING)).toEqual(others(["income:salary"], "from"));
        });

        it("keeps every other account of a split, wherever its own posting is", () => {
            const food: [string, Amount] = ["expenses:food", usd(300)];
            const home: [string, Amount] = ["expenses:home", usd(200)];
            const own: [string, Amount] = [CHECKING, usd(-500)];
            for (const postings of [
                [own, food, home],
                [food, own, home],
                [food, home, own],
            ])
                expect(accountFlow(entry(...postings), CHECKING)).toEqual(others(["expenses:food", "expenses:home"], "to"));
            expect(accountFlow(paycheck, CHECKING)).toEqual(others(["assets:retirement:401k", "income:salary"], "from"));
        });

        it("counts everything below the account as the account, and a name that only starts like it as another", () => {
            const move = entry(["assets:bank:savings", usd(500)], [CHECKING, usd(-400)], ["assets:bankers:cash", usd(-100)]);
            expect(accountFlow(move, "assets:bank")).toEqual(others(["assets:bankers:cash"], "from"));
        });

        it("shows the accounts as ever when none would be left, or the account isn't in the entry", () => {
            const inside = entry(["assets:bank:savings", usd(500)], [CHECKING, usd(-500)]);
            expect(accountFlow(inside, "assets:bank")).toEqual({kind: "flow", source: CHECKING, dest: "assets:bank:savings"});
            expect(accountFlow(entry([CHECKING, usd(0)]), CHECKING)).toEqual({kind: "list", accounts: [CHECKING]});
            expect(accountFlow(groceries, CHECKING)).toEqual(accountFlow(groceries));
            expect(accountFlow(paycheck, null)).toEqual(accountFlow(paycheck));
        });

        it("shows every account where nothing says which way the money went", () => {
            const exchange = txn(1, "2026-07-01", [
                {account: CHECKING, amounts: [usd(-500)]},
                {account: CHECKING, amounts: [eur(400)]},
                {account: "equity:conversion", amounts: [usd(500), eur(-400)]},
            ]);
            expect(accountFlow(exchange, CHECKING)).toEqual({kind: "list", accounts: [CHECKING, "equity:conversion"]});
            const even = entry([CHECKING, usd(500)], ["expenses:food", usd(0)], [CHECKING, usd(-500)]);
            expect(accountFlow(even, CHECKING)).toEqual(accountFlow(even));
        });

        it("counts what an automatic rule adds to the account, and shows no account only a rule posts to", () => {
            const sale = autoSale();
            const amounts = (account: string) => txnFlowAmounts(sale, account).map((amount) => amount.qty);
            // The rule posts to an account the entry doesn't write.
            expect(accountFlow(sale, "liabilities:tax")).toEqual(others(["revenue:sales", "assets:checking"], "to"));
            expect(amounts("liabilities:tax")).toEqual([dec(33333, 3)]);
            // And adds to one that it does.
            expect(accountFlow(sale, "assets:checking")).toEqual(others(["revenue:sales"], "from"));
            expect(amounts("assets:checking")).toEqual([dec(366663, 3)]);
        });

        it("counts the fee that lot tracking splits off a transfer", () => {
            const coins = (qty: number): Amount => ({commodity: "BTC", qty: dec(qty, 2), style: {...eurStyle, decimalPoint: "."}});
            const bare = entry(["assets:wallet", coins(-100)], ["assets:wallet", coins(-1)], ["assets:exchange", coins(100)], ["expenses:fees", coins(1)]);
            const sent: Transaction = {
                ...bare,
                postings: bare.postings.map((posting, at) => (at === 1 ? {...posting, lot: {role: "dispose", generated: true, lots: []}} : posting)),
            };
            expect(accountFlow(sent, "assets:wallet")).toEqual(others(["assets:exchange", "expenses:fees"], "to"));
            expect(txnFlowAmounts(sent, "assets:wallet")).toEqual([coins(101)]);
        });

        it("offers an account that shows for the category, never the one left out", () => {
            const pay = entry([CHECKING, usd(500)], ["income:salary", usd(-500)]);
            expect(categoryOf(pay)).toBe(CHECKING);
            expect(categoryOf(pay, CHECKING)).toBe("income:salary");
            expect(categoryOf(groceries, CHECKING)).toBe("expenses:food:groceries");
        });

        it("leaves out the end of a linked transfer that is the account", () => {
            expect(transferFlow([CHECKING, "liabilities:visa"], CHECKING)).toEqual(others(["liabilities:visa"], "to"));
            expect(transferFlow([CHECKING, "liabilities:visa"], "liabilities:visa")).toEqual(others([CHECKING], "from"));
            const both = {kind: "flow", source: CHECKING, dest: "assets:bank:savings"};
            expect(transferFlow([CHECKING, "assets:bank:savings"], "assets:bank")).toEqual(both);
            expect(transferFlow([CHECKING, "assets:bank:savings"], null)).toEqual(both);
        });

        it("gives the amount that went in or out of the account, not the entry's", () => {
            expect(txnFlowAmounts(paycheck)).toEqual([usd(360000)]);
            expect(txnFlowAmounts(paycheck, CHECKING)).toEqual([usd(320000)]);
            const twice = entry([CHECKING, usd(-500)], ["expenses:food", usd(450)], [CHECKING, usd(50)]);
            expect(txnFlowAmounts(twice, CHECKING)).toEqual([usd(450)]);
            const abroad = entry(["expenses:food", eur(400)], [CHECKING, usd(-450)]);
            expect(txnFlowAmounts(abroad, CHECKING)).toEqual([usd(450)]);
        });

        it("gives the entry's amount where the account isn't left out, or nothing says which way it went", () => {
            const inside = entry(["assets:bank:savings", usd(500)], [CHECKING, usd(-500)]);
            const even = entry([CHECKING, usd(500)], ["expenses:food", usd(0)], [CHECKING, usd(-500)]);
            for (const [txn, account] of [
                [inside, "assets:bank"],
                [groceries, CHECKING],
                [even, CHECKING],
            ] as const)
                expect(txnFlowAmounts(txn, account)).toEqual(txnFlowAmounts(txn));
        });

        it("reads as a card's line", () => {
            expect(accountsText(accountFlow(groceries))).toBe("liabilities:cc:visa → expenses:food:groceries");
            expect(accountsText(accountFlow(paycheck))).toBe("assets:bank:checking · assets:retirement:401k · income:salary");
            expect(accountsText(accountFlow(groceries, "liabilities:cc:visa"))).toBe("→ expenses:food:groceries");
            expect(accountsText(accountFlow(paycheck, CHECKING))).toBe("← assets:retirement:401k · income:salary");
        });
    });

    describe("txnFlowAmounts", () => {
        it("shows the positive (destination) side per commodity", () => {
            const amounts = txnFlowAmounts(groceries);
            expect(amounts).toHaveLength(1);
            expect(amounts[0].commodity).toBe("$");
            expect(amounts[0].qty.m).toBe(5624n);
        });

        it("sums multiple destinations and keeps commodities on separate lines", () => {
            const amounts = txnFlowAmounts(paycheck);
            expect(amounts[0].qty.m).toBe(360000n);
            const fx = txn(13, "2026-07-05", [
                {account: "assets:cash:usd", amounts: [usd(-10000)]},
                {account: "assets:cash:eur", amounts: [eur(9000)]},
            ]);
            expect(txnFlowAmounts(fx).map((a) => a.commodity)).toEqual(["EUR"]);
        });

        it("falls back to |negatives| when nothing is positive, and [] for zero txns", () => {
            const negOnly = txn(14, "2026-07-05", [{account: "assets:cash", amounts: [usd(-500)]}]);
            expect(txnFlowAmounts(negOnly)[0].qty.m).toBe(500n);
            const empty = txn(15, "2026-07-05", [{account: "assets:cash", amounts: []}]);
            expect(txnFlowAmounts(empty)).toEqual([]);
        });
    });

    describe("txnComments", () => {
        it("collects the txn comment and account-prefixed posting comments", () => {
            const commented = txn(16, "2026-07-05", [{account: "expenses:misc", amounts: [usd(100)], comment: "see receipt"}], {comment: "quarterly true-up"});
            expect(txnComments(commented)).toEqual(["quarterly true-up", "expenses:misc: see receipt"]);
            expect(txnComments(groceries)).toEqual([]);
        });

        it("leaves ids out, and a comment that is only an id altogether", () => {
            const imported = txn(
                17,
                "2026-07-05",
                [
                    {account: "expenses:misc", amounts: [usd(100)], comment: "id: a1, receipt kept"},
                    {account: "assets:bank", amounts: [usd(-100)], comment: "id: a2"},
                ],
                {comment: "Weekly shop, id: qif-3f1c0a9d2b7e4410"}
            );
            expect(txnComments(imported)).toEqual(["Weekly shop", "expenses:misc: receipt kept"]);
        });
    });

    describe("formatTotals", () => {
        it("formats per-commodity lines in each commodity's style, sorted by commodity", () => {
            const styles = new Map([
                ["$", usdStyle],
                ["EUR", eurStyle],
            ]);
            const totals: MixedAmount = new Map([
                ["EUR", dec(-4500, 2)],
                ["$", dec(123456, 2)],
            ]);
            expect(formatTotals(totals, styles)).toEqual([
                {text: "$1,234.56", negative: false},
                {text: "-45,00 EUR", negative: true},
            ]);
        });

        it("falls back to a neutral style for commodities never seen in the journal", () => {
            const lines = formatTotals(new Map([["BTC", dec(5, 1)]]), new Map());
            expect(lines).toEqual([{text: "0.5 BTC", negative: false}]);
        });
    });

    describe("periodLabel", () => {
        it("labels closed, open-ended, and unbounded ranges", () => {
            expect(periodLabel("2026-07-01", "2026-07-31")).toBe("2026-07-01 – 2026-07-31");
            expect(periodLabel("2026-07-01", null)).toBe("from 2026-07-01");
            expect(periodLabel(null, "2026-07-31")).toBe("through 2026-07-31");
            expect(periodLabel(null, null)).toBe("all dates");
        });
    });

    describe("computeWindow", () => {
        it("covers the viewport plus overscan and clamps at both ends", () => {
            const top = computeWindow(0, 800, 40, 1000, 12);
            expect(top.start).toBe(0);
            expect(top.end).toBe(Math.ceil(800 / 40) + 12);
            expect(top.padTop).toBe(0);
            const mid = computeWindow(4000, 800, 40, 1000, 12);
            expect(mid.start).toBe(100 - 12);
            expect(mid.end).toBe(120 + 12);
            const bottom = computeWindow(1000 * 40, 800, 40, 1000, 12);
            expect(bottom.end).toBe(1000);
            expect(bottom.padBottom).toBe(0);
            expect(computeWindow(0, 800, 40, 0, 12)).toEqual({start: 0, end: 0, padTop: 0, padBottom: 0});
        });

        it("preserves total scroll height: padTop + rendered*pitch + padBottom === total*pitch", () => {
            for (const scrollTop of [0, 37, 4000, 123456, 39999 * 40]) {
                const w = computeWindow(scrollTop, 800, 40, 40000, 12);
                expect(w.padTop + (w.end - w.start) * 40 + w.padBottom).toBe(40000 * 40);
            }
        });
    });

    describe("centerOffset", () => {
        it("REGRESSION: matches the formula the problems drawer has always used", () => {
            // Extracted verbatim from `TransactionTable.scrollToTxn` so the
            // cursor work could share it. This pins the drawer's behaviour as
            // unchanged — if the arithmetic drifts, the jump-to-problem feature
            // starts landing somewhere else and nothing else would notice.
            for (const position of [0, 1, 27, 184]) {
                const expected = Math.max(0, position * 40 - Math.max(0, 600 - 40) / 2);
                expect(centerOffset(position, 40, 600)).toBe(expected);
            }
        });

        it("never scrolls above the top", () => {
            expect(centerOffset(0, 40, 600)).toBe(0);
        });
    });

    describe("nearestOffset", () => {
        // 600px viewport, 40px rows, 1000 rows: rows 0..14 are visible at rest.
        const at = (scrollTop: number, position: number, headroom = 0) => nearestOffset(scrollTop, position, 40, 40, 600, 1000, headroom);

        it("does nothing when the row is already fully visible", () => {
            // The whole point of a cursor scroll: j and k must not throw the page
            // around on every keystroke.
            expect(at(0, 5)).toBe(0);
        });

        it("scrolls down by the minimum needed", () => {
            // Row 15's bottom is 640, the viewport ends at 600 → move exactly 40.
            expect(at(0, 15)).toBe(40);
        });

        it("scrolls up by the minimum needed", () => {
            expect(at(400, 5)).toBe(200);
        });

        it("parks a row scrolled up to immediately below the sticky header", () => {
            // The <thead> is sticky INSIDE the scroll box, so it paints over the
            // top of a viewport that clientHeight counts in full. Row 10 lives at
            // 36 + 400 = 436, so scrolling to 400 puts its top exactly at the
            // header's lower edge — visible, with nothing wasted.
            expect(at(500, 10, 36)).toBe(400);
        });

        it("does not scroll at all when the header already clears the row", () => {
            expect(at(400, 10, 36)).toBe(400);
        });

        it("REGRESSION: reaches the last row past a sticky header", () => {
            // The bug Playwright caught and jsdom never could. A sticky header
            // still occupies flow space, so row N starts at `headroom + N*pitch`.
            // Treating rows as starting at 0 under-scrolled by exactly the
            // header's height and left the last row below the fold.
            expect(at(0, 999, 36)).toBe(36 + 1000 * 40 - 600);
        });

        it("clamps to the bottom of the list", () => {
            expect(at(0, 999)).toBe(1000 * 40 - 600);
        });

        it("never returns a negative offset", () => {
            expect(nearestOffset(0, 0, 40, 40, 600, 1000, 36)).toBe(0);
        });

        it("handles a list shorter than the viewport", () => {
            expect(nearestOffset(0, 2, 40, 40, 600, 3)).toBe(0);
        });

        it("accounts for a row shorter than its pitch, as in card mode", () => {
            // A 96px card in a 104px slot, with the wrapper's 8px top padding.
            expect(nearestOffset(0, 6, 104, 96, 600, 100, 0, 8)).toBe(8 + 6 * 104 + 96 - 600);
        });
    });

    describe("halfPageRows", () => {
        it("is half a viewport of rows", () => {
            expect(halfPageRows(600, 40)).toBe(7);
        });

        it("is never zero, so Ctrl-d is never a silent no-op", () => {
            expect(halfPageRows(40, 104)).toBe(1);
            expect(halfPageRows(0, 40)).toBe(1);
        });
    });

    describe("nextStatus", () => {
        it("cycles unmarked → pending → cleared → unmarked", () => {
            expect(nextStatus("unmarked")).toBe("pending");
            expect(nextStatus("pending")).toBe("cleared");
            expect(nextStatus("cleared")).toBe("unmarked");
        });
    });

    describe("50k synthetic dataset", () => {
        const big: Transaction[] = Array.from({length: 50_000}, (_, i) => {
            const year = 2020 + (i % 6);
            const month = 1 + (i % 12);
            const day = 1 + (i % 28);
            const pad = (n: number): string => String(n).padStart(2, "0");
            return txn(
                i + 1,
                `${year}-${pad(month)}-${pad(day)}`,
                [
                    {account: `expenses:cat${i % 40}:sub${i % 7}`, amounts: [usd(100 + (i % 9000))]},
                    {account: i % 2 === 0 ? "assets:bank:checking" : "liabilities:cc:visa", amounts: [usd(-(100 + (i % 9000)))]},
                ],
                {description: `synthetic vendor ${i % 500}`}
            );
        });

        it("keeps the rendered-row count independent of total row count at any scroll offset", () => {
            const viewport = 800;
            const pitch = 40;
            const overscan = 12;
            const maxRendered = Math.ceil(viewport / pitch) + 1 + 2 * overscan;
            for (const scrollTop of [0, 1, 999, 100_000, 1_234_567, 50_000 * pitch - viewport, 50_000 * pitch]) {
                const w = computeWindow(scrollTop, viewport, pitch, big.length, overscan);
                expect(w.end - w.start).toBeLessThanOrEqual(maxRendered);
                expect(w.padTop + (w.end - w.start) * pitch + w.padBottom).toBe(big.length * pitch);
            }
        });
    });
});

describe("expanded transfer slots", () => {
    it("adds two slots per expanded row, ignoring duplicates and rows past the end", () => {
        expect(expandedWithin([7, 2, 2, 12, -1], 10)).toEqual([2, 7]);
        expect(displayTotal(10, [2, 7, 12])).toBe(14);
        expect(displayTotal(10, [])).toBe(10);
    });

    it("maps each slot to its row or half, and each row back to its slot", () => {
        const open = [1, 3];
        // rows 0..4 → slots: 0, 1, [2 3], 4, 5, [6 7], 8
        const slots = Array.from({length: displayTotal(5, open)}, (_, at) => slotAt(at, open));
        expect(slots).toEqual([
            {position: 0, half: null},
            {position: 1, half: null},
            {position: 1, half: 0},
            {position: 1, half: 1},
            {position: 2, half: null},
            {position: 3, half: null},
            {position: 3, half: 0},
            {position: 3, half: 1},
            {position: 4, half: null},
        ]);
        for (let position = 0; position < 5; position += 1) expect(slotAt(slotOf(position, open), open)).toEqual({position, half: null});
    });

    it("is the identity with nothing expanded", () => {
        expect(slotAt(4, [])).toEqual({position: 4, half: null});
        expect(slotOf(4, [])).toBe(4);
    });
});

describe("UNIT listGeometry (interface scale)", () => {
    it("is the h-10 row and the h-20 + mb-2 card at 100 %", () => {
        expect(listGeometry(1024, 16)).toEqual({mode: "table", pitch: 40, rowHeight: 40, topInset: 0});
        expect(listGeometry(375, 16)).toEqual({mode: "card", pitch: 88, rowHeight: 80, topInset: 8});
    });

    it("turns to cards below md (48rem) less main's padding: an iPad mini's 744pt portrait gets cards", () => {
        expect(listGeometry(735, 16).mode).toBe("card");
        expect(listGeometry(712, 16).mode).toBe("card");
        expect(listGeometry(736, 16).mode).toBe("table");
    });

    it("doubles at 200 %, where an h-10 row is 80px", () => {
        expect(listGeometry(2048, 32)).toEqual({mode: "table", pitch: 80, rowHeight: 80, topInset: 0});
        expect(listGeometry(750, 32)).toEqual({mode: "card", pitch: 176, rowHeight: 160, topInset: 16});
    });

    it("moves the card breakpoint with the root: rem columns stop fitting sooner at 200 %", () => {
        expect(listGeometry(1024, 16).mode).toBe("table");
        expect(listGeometry(1024, 32).mode).toBe("card");
        expect(listGeometry(1024, 11.2).mode).toBe("table");
    });

    it("windows the same rows at 200 % for twice the scroll offset", () => {
        const at100 = computeWindow(4000, 600, listGeometry(1024, 16).pitch, 10_000, 12);
        const at200 = computeWindow(8000, 1200, listGeometry(2048, 32).pitch, 10_000, 12);
        expect({start: at200.start, end: at200.end}).toEqual({start: at100.start, end: at100.end});
        expect(at200.padTop).toBe(at100.padTop * 2);
    });
});

describe("UNIT cardDate", () => {
    it("drops the year in the current year", () => {
        expect(cardDate("2026-06-20", "2026-11-13")).toBe("Jun 20");
        expect(cardDate("2026-01-05", "2026-11-13")).toBe("Jan 5");
    });

    it("adds the year otherwise", () => {
        expect(cardDate("2025-12-31", "2026-11-13")).toBe("Dec 31, 2025");
    });
});

describe("footerNoun", () => {
    it("counts transactions unless the view folds something into one row", () => {
        expect(footerNoun(null, false)).toBe("transaction");
        // An accrual ledger whose filter holds no recognition group row (the
        // startup-metrics books): still transactions.
        expect(footerNoun({transfers: 0, recognitionGrouped: 0}, false)).toBe("transaction");
        expect(footerNoun({transfers: 2, recognitionGrouped: 0}, false)).toBe("row");
        expect(footerNoun({transfers: 0, recognitionGrouped: 10}, false)).toBe("row");
    });

    it("ignores recognition groups while a running balance is pinned (nothing is grouped then)", () => {
        expect(footerNoun({transfers: 0, recognitionGrouped: 10}, true)).toBe("transaction");
        expect(footerNoun({transfers: 1, recognitionGrouped: 10}, true)).toBe("row");
    });
});

describe("UNIT rows modes", () => {
    it("Debit and Credit, and the d toggle, show every posting; otherwise the Rows setting decides", () => {
        expect(requestedRowsMode({journalRows: "auto", journalDetail: false, journalAmounts: "signed"})).toBe("auto");
        expect(requestedRowsMode({journalRows: "compact", journalDetail: false, journalAmounts: "signed"})).toBe("compact");
        expect(requestedRowsMode({journalRows: "compact", journalDetail: true, journalAmounts: "signed"})).toBe("detail");
        expect(requestedRowsMode({journalRows: "compact", journalDetail: false, journalAmounts: "debitCredit"})).toBe("detail");
    });

    it("keeps Accounts and Amount on outside compact rows, and the rest as the user set them", () => {
        const columns = {date: true, status: false, description: true, accounts: false, amount: false};
        expect(effectiveColumns(columns, "compact")).toBe(columns);
        expect(effectiveColumns(columns, "auto")).toEqual({...columns, accounts: true, amount: true});
        expect(effectiveColumns(columns, "detail").status).toBe(false);
    });
});

describe("UNIT csvNote", () => {
    const plain: Transaction = {index: 1, date: "2026-03-01", status: "unmarked", description: "x", code: "", comment: "", tags: [], postings: []};

    it("is null for an entry a journal file holds", () => {
        expect(csvNote(plain)).toBeNull();
    });

    it("names the row, the data and the rules of one made from CSV data", () => {
        const note = csvNote({...plain, csv: {file: "data/bank.csv", line: 4, rules: "data/bank.csv.rules"}});
        expect(note).toContain("line 4 of data/bank.csv");
        expect(note).toContain("data/bank.csv.rules");
        expect(note).toContain("read-only");
    });
});
