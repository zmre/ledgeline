// Stages a scratch copy of one fixture set for a docs-screenshot engine.
//
//     bun docs-screenshots/stage.ts <set>
//
// Every engine the docs harness launches runs over a COPY under
// `target/docs-screenshots/<set>/`, never over `fixtures/` directly, for two
// reasons:
//
// 1. Nothing a shot does can rewrite a committed fixture. The e2e suite asserts
//    exact numbers from those files; a stray Save here must not move them.
// 2. The engine's rules-discovery scan root is the journal's directory. Over
//    `fixtures/` that lists the whole test corpus (edge cases, golden files,
//    scratch dirs), which is not what a reader's ledger looks like. The copy
//    holds one journal plus a small, realistic `imports/` folder.
//
// `target/` is gitignored and is not a discovery root for any e2e engine, so a
// leftover copy cannot leak into the e2e suite the way a dir under `fixtures/`
// would.
import {appendFileSync, copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync} from "node:fs";
import {dirname, join, resolve} from "node:path";
import {DEMO_MARKER} from "../demo-video/marker";

const REPO = resolve(import.meta.dirname, "../..");
const FIXTURES = join(REPO, "fixtures");

/** `[source under fixtures/, destination under the set's dir]` pairs. */
type FixtureSet = Readonly<{
    files: ReadonlyArray<readonly [string, string]>;
    /** Literal text swaps in a copied file, applied before `append`. */
    replace?: Readonly<Record<string, ReadonlyArray<readonly [string, string]>>>;
    append?: Readonly<Record<string, string>>;
    /** Files whose `Payee | note` descriptions become `Payee  ; note`, after `append` (see notesToComments). */
    notesAsComments?: ReadonlyArray<string>;
    /** Swaps in sample.journal after `append`: a declaration line gains its tags. */
    tagged?: ReadonlyArray<readonly [string, string]>;
}>;

// Directives appended to the COPY only. They rename account names no posting
// uses, so no balance, report or check in the copy differs from the fixture —
// they exist so Settings → Account Aliases has rows to show.
const DOCS_ALIASES = `
; Added by web/docs-screenshots/stage.ts for the Account Aliases screenshot.
; None of these names appear in a posting, so no total changes.
alias Chase Checking 1234 = assets:bank:checking
alias Chase Sapphire Visa = liabilities:cc:visa
alias /^Vanguard Brokerage/ = assets:broker:taxable
`;

// The demo video's copy only (web/demo-video/). The sample's TSLA becomes
// GOOGL (a demo shouldn't lean on a brand some viewers react to), and its
// deliberate holdings problems (the GOOGL-née-TSLA sale with no buy, GLD and it
// unpriced) are made good, along with two more holdings for the pie, so no
// warning banner sits over the Balance Sheet or Holdings. demo.demo.ts shows
// the file's tail only up to DEMO_MARKER.
const DEMO_SWAPS = [
    ["TSLA", "GOOGL"],
    ["tsla", "googl"],
    // TSLA's sale price, far above GOOGL's: it reads as a +350% gain.
    ["-2 GOOGL @ $315.00", "-2 GOOGL @ $289.00"],
] as const;
const DEMO_CLEANUP = `
${DEMO_MARKER}
account assets:broker:taxable:brkb    ; type: A
account assets:broker:taxable:cost    ; type: A
commodity 1.0 BRKB
commodity 1.0 COST

2025-01-15 * Fidelity | buy GOOGL, BRKB and COST
    assets:broker:taxable:googl      5 GOOGL @ $192.00
    assets:broker:taxable:brkb       4 BRKB @ $455.00
    assets:broker:taxable:cost       2 COST @ $880.00
    assets:broker:taxable:cash

P 2025-03-31 GOOGL $165.40
P 2025-06-30 GOOGL $262.80
P 2025-12-31 GOOGL $248.10
P 2026-06-30 GOOGL $296.30
P 2025-03-31 BRKB $512.80
P 2025-06-30 BRKB $501.30
P 2025-12-31 BRKB $488.60
P 2026-06-30 BRKB $497.20
P 2025-03-31 COST $978.50
P 2025-06-30 COST $955.70
P 2025-12-31 COST $931.20
P 2026-06-30 COST $1,012.40
P 2026-06-30 GLD $214.60
`;

// The sample writes `Payee | note` on nearly every entry, and most of its notes
// only repeat the category. The demo's copy reads the way people keep books:
// the payee alone, and a comment where there is something to add.
const CATEGORY_NOTES: ReadonlySet<string> = new Set([
    "rent",
    "streaming",
    "monthly membership",
    "weekly groceries",
    "holiday groceries",
    "groceries",
    "electricity",
    "fuel",
    "dinner",
    "dinner out",
    "breakfast",
]);
const notesToComments = (journal: string): string =>
    journal.replace(/^(\d{4}-\d{2}-\d{2} [^|;\n]*?) \| ([^;\n]*?)(?: *; *(.*))?$/gm, (_line, head: string, note: string, comment?: string) => {
        const comments = [CATEGORY_NOTES.has(note) ? undefined : note, comment].filter(Boolean);
        return comments.length > 0 ? `${head}  ; ${comments.join(", ")}` : head;
    });

// The Holdings shots' portfolio: the demo's cleaned-up holdings, with every
// commodity tagged, so the pie divides by category without asking Yahoo.
const PORTFOLIO_TAGS = [
    ["commodity 1.0000 AAPL", "commodity 1.0000 AAPL  ; assetclass: equity, type: stock, sector: Technology, industry: Consumer Electronics"],
    ["commodity 1.0 VTI", "commodity 1.0 VTI  ; assetclass: equity, type: etf, sector: Diversified, category: Large Blend, risk: Average"],
    ["commodity 1.0 GLD", "commodity 1.0 GLD  ; assetclass: Commodities, type: etf, sector: Gold, category: Commodities Focused, risk: Average"],
    ["commodity 1.0 GOOGL", "commodity 1.0 GOOGL  ; assetclass: equity, type: stock, sector: Communication Services, industry: Internet Content"],
    ["commodity 1.0 BRKB", "commodity 1.0 BRKB  ; assetclass: equity, type: stock, sector: Financials, industry: Insurance"],
    ["commodity 1.0 COST", "commodity 1.0 COST  ; assetclass: equity, type: stock, sector: Consumer Staples, industry: Discount Stores"],
] as const;

const SYNC_BROKEN_TOML = `# Staged by web/docs-screenshots/stage.ts for the bank sync problem shot.
[[sync.connection]]
id = "docs-bridge"
name = "SimpleFIN Bridge"
kind = "simplefin"

[[sync.account]]
connection = "docs-bridge"
remoteId = "ACT-harbor-visa"
label = "Harbor Card Services · Visa ••3310"
journalAccount = "liabilities:cc:visa"
rules = "harbor.sync.csv.rules"
target = "sample.journal"
startDate = 2026-07-04
balanceSign = 1
enabled = true
`;

const SETS: Readonly<Record<string, FixtureSet>> = {
    sample: {
        files: [
            ["sample.journal", "sample.journal"],
            // The scenario list's demo file, written as a person writes one: section
            // headings, a note, a turned-off alternative, a step change, an asset rule, a one-off,
            // an `=` rule, a balanced transfer and a deferred-revenue pair. It carries no comment
            // about itself, because every comment in it is an entry on screen. Named
            // projection-*.journal only here: the e2e engine scans fixtures/, and its picker spec
            // expects no "Projections" group there.
            ["docs/scenario-demo.journal", "projection-series-a.journal"],
            ["rules/simple/checking.csv.rules", "imports/checking.csv.rules"],
            ["rules/simple/checking.csv", "imports/checking.csv"],
            ["rules/simple/creditcard1.csv.rules", "imports/creditcard1.csv.rules"],
            ["rules/simple/creditcard1.csv", "imports/creditcard1.csv"],
        ],
        append: {"sample.journal": DOCS_ALIASES},
    },
    // Holdings: demo's portfolio, tagged (PORTFOLIO_TAGS).
    portfolio: {
        files: [["sample.journal", "sample.journal"]],
        append: {"sample.journal": DEMO_CLEANUP},
        replace: {"sample.journal": DEMO_SWAPS},
        tagged: PORTFOLIO_TAGS,
    },
    // Rupee books with dollar and euro cash and shares: every report's Commodities button.
    currencies: {files: [["conversions/multi-currency.journal", "books.journal"]]},
    // The assistant, answering from docs-screenshots/assistant-script.json. It has its
    // own copy of the books.
    // `expenses:unknown` is the one account the sample never declares; declared here so that
    // the proposal's `hledger check accounts` has a clean start.
    assistant: {
        files: [["sample.journal", "sample.journal"]],
        replace: {"sample.journal": [["account expenses:shopping\n", "account expenses:shopping\naccount expenses:unknown\n"]]},
    },
    budget: {files: [["budget/basic.journal", "basic.journal"]]},
    subscriptions: {files: [["subscriptions/basic.journal", "basic.journal"]]},
    // Transaction review, read as of the fixture's TODAY, 2026-10-30.
    // `review-2025.journal` is the main file's include.
    review: {
        files: [
            ["review/review.journal", "review.journal"],
            ["review/review-2025.journal", "review-2025.journal"],
        ],
    },
    // Transfer matching, read as of 2027-01-31: one file per bank
    // feed, included by the main file.
    // Bank sync: sample.journal plus a manual rules file for the
    // checking account, so linking Lakeside offers to share its categories.
    // The engine's LEDGELINE_FEED_FAKE serves fixtures/feeds/fake-bridge/.
    sync: {
        files: [
            ["sample.journal", "sample.journal"],
            ["rules/simple/checking.csv.rules", "imports/checking.csv.rules"],
        ],
    },
    // The same, served by fixtures/feeds/fake-bridge-broken/ (con.auth on
    // Harbor), with Harbor already linked so one sync shows the problem.
    syncBroken: {
        files: [
            ["sample.journal", "sample.journal"],
            ["import/shared-categories/feed/checking.sync.csv.rules", "harbor.sync.csv.rules"],
        ],
        append: {"ledgeline.toml": SYNC_BROKEN_TOML},
    },
    // Revenue and expense recognition, read as of 2026-11-17: the
    // books, their per-year include, the recognition file and `[books]`.
    // Coins tagged `type: crypto`, prices on weekends.
    crypto: {
        files: [
            ["crypto/crypto.journal", "crypto.journal"],
            ["crypto/prices.journal", "prices.journal"],
        ],
    },
    // hledger 2 lot tracking. AAPL tracked FIFO with a sale whose
    // gain is inferred, VTI untracked (the e2e lots book).
    lots: {files: [["lots-e2e/books.journal", "books.journal"]]},
    accrual: {
        files: [
            ["accrual/books.journal", "books.journal"],
            ["accrual/books-2025.journal", "books-2025.journal"],
            ["accrual/recognition.journal", "recognition.journal"],
            ["accrual/ledgeline.toml", "ledgeline.toml"],
        ],
    },
    // The demo video (web/demo-video/): its own copies, because the demo DOES
    // write — it appends a transaction and saves review cards — and the docs
    // shots over `sample`/`review` must not see that.
    demo: {
        files: [["sample.journal", "sample.journal"]],
        replace: {"sample.journal": DEMO_SWAPS},
        append: {"sample.journal": DEMO_CLEANUP},
        notesAsComments: ["sample.journal"],
    },
    demoReview: {
        files: [
            ["review/review.journal", "review.journal"],
            ["review/review-2025.journal", "review-2025.journal"],
        ],
    },
    matching: {
        files: [
            ["matching.journal", "matching.journal"],
            ["matching/checking.journal", "matching/checking.journal"],
            ["matching/savings.journal", "matching/savings.journal"],
            ["matching/amex.journal", "matching/amex.journal"],
            ["matching/billpay.journal", "matching/billpay.journal"],
        ],
    },
};

const stage = (name: string): string => {
    const set = SETS[name];
    if (!set) throw new Error(`unknown fixture set "${name}" (known: ${Object.keys(SETS).join(", ")})`);
    const dest = join(REPO, "target", "docs-screenshots", name);
    rmSync(dest, {recursive: true, force: true});
    for (const [from, to] of set.files) {
        const target = join(dest, to);
        mkdirSync(dirname(target), {recursive: true});
        copyFileSync(join(FIXTURES, from), target);
    }
    for (const [file, swaps] of Object.entries(set.replace ?? {})) {
        const path = join(dest, file);
        writeFileSync(
            path,
            swaps.reduce((text, [from, to]) => text.replaceAll(from, to), readFileSync(path, "utf8"))
        );
    }
    for (const [file, text] of Object.entries(set.append ?? {})) appendFileSync(join(dest, file), text);
    for (const file of set.notesAsComments ?? []) {
        const path = join(dest, file);
        writeFileSync(path, notesToComments(readFileSync(path, "utf8")));
    }
    if (set.tagged) {
        const path = join(dest, "sample.journal");
        const lines = readFileSync(path, "utf8").split("\n");
        for (const [from, to] of set.tagged) {
            const at = lines.indexOf(from);
            if (at < 0) throw new Error(`no line "${from}" to tag in ${path}`);
            lines[at] = to;
        }
        writeFileSync(path, lines.join("\n"));
    }
    return dest;
};

const name = process.argv[2];
if (!name) throw new Error("usage: bun docs-screenshots/stage.ts <set>");
console.log(`staged ${name} → ${stage(name)}`);
