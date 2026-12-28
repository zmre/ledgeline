// The Projections domain model: a what-if scenario, and what projecting it
// forward produces.
//
// These mirror the Rust wire in `crates/ledgeline-server/src/projections_api.rs`
// one for one, by hand, as every other native type in this app does. Two facts
// from that file are load-bearing everywhere below and are restated here because
// nothing in the type system can enforce them:
//
//  1. A LINE'S `amount` CARRIES THE JOURNAL'S OWN SIGN. A revenue line is
//     NEGATIVE (`(income:salary) $-5188.33`) and an expense line is positive,
//     exactly as the postings are written. The list shows that figure and
//     the dialog takes it as is: nothing re-signs it.
//  2. The projection's STATEMENTS are the Reports tab's own: the
//     balance sheet, income statement and cash flow statement over the real
//     journal before the cutoff plus the scenario's generated transactions
//     after it, in the Reports tab's signs. Nothing here re-signs them.
//
// Pure module: no Svelte, no DOM, so every helper over these is unit-testable
// under node.

import type {Dec, MixedAmount} from "#lib/domain/money.js";
import type {ISODate, Transaction} from "#lib/domain/types.js";
import type {AutoRuleForm} from "#lib/autoRules/ruleForm.js";
import type {AccountType} from "#lib/domain/accountClass.js";
import type {AccountReport, BalanceSheetColumns, CashFlowStatement, IncomeStatementReport} from "#lib/reports/types.js";

/** The unit a growth rate steps on. */
export type GrowthUnit = "week" | "month" | "year";
export const GROWTH_UNITS: readonly GrowthUnit[] = ["week", "month", "year"];

/** Where a line came from: the user's journal, or an average estimated from history. */
export type LineSource = "journal" | "unbudgeted";
export const LINE_SOURCES: readonly LineSource[] = ["journal", "unbudgeted"];

/**
 * What a recurring row IS: a per-period flow, or a balance that compounds.
 *
 * The discriminator is this field and never the account's type. `assets:cash`
 * is a legitimate destination for a one-off flow and a legitimate asset row, so
 * a reader that guessed from the account would reclassify one of them on every
 * round trip — which is why the engine puts it on the wire explicitly.
 *
 * An `asset` row's `amount` is its per-period CONTRIBUTION (zero when the
 * balance only compounds), its `growth` is the rate the BALANCE compounds at,
 * and `opening` may override the journal's balance for that account.
 */
export type LineRole = "flow" | "asset";
export const LINE_ROLES: readonly LineRole[] = ["flow", "asset"];

/**
 * One of the five fixed intervals a line's period can step by, bounds aside.
 *
 * The engine re-parses `raw` and ignores everything else.
 */
export type ScenarioInterval = "daily" | "weekly" | "monthly" | "quarterly" | "yearly";
export const SCENARIO_INTERVALS: readonly ScenarioInterval[] = ["daily", "weekly", "monthly", "quarterly", "yearly"];

/**
 * A single-commodity amount.
 *
 * `precision` is the DISPLAY precision and is not `quantity.p`. It travels back
 * to the engine untouched because the growth curve rounds to it at every step —
 * a client that dropped it would get a different, and wrong, curve.
 */
export interface ScenarioAmount {
    commodity: string;
    quantity: Dec;
    precision: number;
    /**
     * The amount's cost and lot as the file writes them (`@ $1.15`,
     * `{$250.00}`), absent when it has neither. Opaque: the editor never shows,
     * reads or edits it, only keeps it on the amount it came with and sends it
     * back, so a run, a preview and a save all price the amount as the file
     * does. A new quantity keeps it at the same unit price (`annotatedQuantity`);
     * a new amount starts without one.
     */
    annotation?: string;
    /**
     * The quantity `annotation` was served on, remembered by the first
     * quantity edit of an annotated amount (`amountWithQuantity`). The engine
     * moves a total cost (`@@`) or a total lot (`{{…}}`) from it to the new
     * quantity at the same unit price, as a growing line's forecast does; a
     * unit cost or lot stays as it is. Absent: the annotation is on `quantity`
     * itself.
     */
    annotatedQuantity?: Dec;
}

/** A recurrence, in the three readings the table needs. Only `raw` is read back by the engine. */
export interface ScenarioPeriod {
    /** The period expression as it would be written in a journal. The round-trip field. */
    raw: string;
    /**
     * `daily`…`yearly` when `raw` steps by one of the five intervals, BOUNDED
     * OR NOT (`monthly from 2026-11-01` is `monthly`), else null. `raw` is
     * rebuilt as `simple [from D] [to D]`.
     */
    simple: ScenarioInterval | null;
    /**
     * When `simple` is null but the bounds can still be rewritten: the interval
     * words as written (`every 15th day of month`), which `raw` is rebuilt
     * around. Null when `simple` is set, and when the bounds cannot be
     * rewritten at all (a one-off, or a recurrence the engine does not
     * understand) — `raw` is then the only reading of the period.
     */
    base: string | null;
    /** Inclusive start, or null. */
    from: ISODate | null;
    /** EXCLUSIVE end, as hledger writes `to`, or null. */
    to: ISODate | null;
}

/** A stepwise growth rate. `rate` is a FRACTION (0.03); the `%` belongs to the UI. */
export interface Growth {
    rate: Dec;
    unit: GrowthUnit;
}

/**
 * Which kind of flow the ENGINE says a line is (`projections::line_section`):
 * income, expense, a compounding asset, or a one-off. Decoded and kept with
 * the line (`ScenarioLine.resolved`), but the list no longer reads it: since
 * 2026-10-29 it badges each posting by its account's TYPE instead.
 */
export type LineSection = "income" | "expense" | "asset" | "oneoff";

/** The kinds of recurring line the Add menu creates, each opened on its account tree's prefix (`sectionPrefix`). */
export type AddSection = "income" | "expense" | "asset";

/** One recurring row of the what-if table. */
export interface ScenarioLine {
    /** The LOGICAL row: two bounded segments of one step change share it. */
    id: string;
    /** The SOURCE RULE: every posting of one `~` block shares it, which is what the engine's cash and net-worth guards are scoped to. */
    group: string;
    /** A per-period flow, or a balance that compounds. */
    role: LineRole;
    account: string;
    /**
     * Signed as the journal writes it — see fact (1) at the top of this file.
     * For an `asset` row, the per-period CONTRIBUTION (a minus withdraws),
     * zero when the balance only compounds.
     */
    amount: ScenarioAmount;
    period: ScenarioPeriod;
    growth: Growth | null;
    /**
     * `asset` rows only: an override of the journal's balance at the projection
     * start. `null` — the normal case — means "use the journal's own", and only
     * the DIFFERENCE between an override and the journal's figure ever reaches
     * the net-worth series.
     */
    opening: ScenarioAmount | null;
    note: string;
    /**
     * The account this line balances against. `null` is a
     * line from before counter-accounts: the engine books it to the default counter-account and
     * a save writes that default. The editor shows that default greyed
     * (`ForecastDefaults.lines`, keyed by `group`).
     *
     * ONE PER RULE: it is the block's amountless posting, so the editor sets it
     * on every line of the `group` at once.
     */
    counter: string | null;
    /** `asset` rows only: the gains account; `null` is `equity:unrealized gains`. */
    gains: string | null;
    source: LineSource;
    /**
     * The signed quantity the engine served, kept once the amount is edited
     * (`withQuantity`), so a seeded description can tell it is out of date
     * (`noteIsStale`). Client-only: never sent. The amount is always signed as
     * the file writes it.
     */
    served?: Dec;
    /**
     * The section the ENGINE placed this line in, and the role, account and
     * period it placed it for (`projections::line_section`), valid
     * while those three are unchanged, so an edit clears it. Absent from a body
     * that predates it. Nothing reads it now (see `LineSection`); it stays so
     * the wire's `section` key is still checked.
     */
    resolved?: Readonly<{role: LineRole; account: string; raw: string; section: LineSection}>;
    /**
     * The posting's own comment, Ledgeline's tags (`line`, `growth`, `opening`,
     * `gains`) taken out, one line per `\n`; `""` for none. Sent
     * back as it came, so a save keeps it.
     */
    comment: string;
    /** The rule's header comment, as `comment`. Every line of one `group` carries the same one. */
    ruleComment: string;
}

/** One account/amount pair of a dated event. Always one account and one amount. */
export interface EventPosting {
    account: string;
    amount: ScenarioAmount;
    /** The posting's own comment; `""` for none. */
    comment: string;
}

/** A dated one-off. Its postings decide whether it touches the P&L, the balance sheet, or both. */
export interface ScenarioEvent {
    id: string;
    date: ISODate;
    description: string;
    postings: EventPosting[];
    /** The account the event balances against, or `null`. */
    counter: string | null;
    /** The block's header comment; `""` for none. */
    comment: string;
}

/** What one piece of a scenario file is. */
export type ItemKind = "rule" | "event" | "auto" | "comment" | "fixed";
export const ITEM_KINDS: readonly ItemKind[] = ["rule", "event", "auto", "comment", "fixed"];

/**
 * One piece of the scenario's file, in file order.
 *
 * `Scenario.layout` lists every entry exactly once: a rule by its lines'
 * `group`, a one-off by its `id`, an `=` rule, comment or piece of file text by
 * its `key`.
 */
export interface LayoutItem {
    kind: ItemKind;
    key: string;
    /** The piece of the file it was read from, or `null` for a new one. A hint for keeping its bytes. */
    origin: number | null;
    /**
     * Commented out: only ever true for a rule, a one-off or an
     * `=` rule. A disabled entry is in `lines`/`events`/`autoRules` like any
     * other, and this flag is the ONE place that says it is off — the engine
     * never runs it, and `projectable` leaves it out of a run.
     */
    disabled: boolean;
    /** The comment attached directly above the entry, exactly as the file states it (prefixes, `\n` ends); `""` for none. */
    attached: string;
    /**
     * UI-only: the attached comment as EDITED here, display text without `; `
     * prefixes. Present, it is sent as `attachedText` in place of `attached`,
     * and the engine writes it `; ` + line.
     */
    attachedText?: string;
    /** The piece's exact text, attached comment included, `\n` line ends: what a save writes while it is unchanged. `""` for a new entry. */
    raw: string;
}

/** How a free-standing comment piece reads. */
export type CommentStyle = "note" | "section" | "block";
export const COMMENT_STYLES: readonly CommentStyle[] = ["note", "section", "block"];

/** A free-standing comment piece of the scenario's file. */
export interface ScenarioComment {
    key: string;
    style: CommentStyle;
    /** The text exactly as the file states it, prefixes included, `\n` line ends. Sent back unchanged, it keeps its bytes. */
    raw: string;
    /** The display form: prefixes stripped, a section's divider lines dropped; a `block` verbatim. Derived. */
    text: string;
    /**
     * UI-only: `text` or `style` was edited (or the comment added) here, so a
     * save sends the text for the engine to render, with `raw` as `previous`.
     */
    edited?: boolean;
}

/** File text the scenario carries but does not model (`account`, `commodity`, transactions …). Read-only. */
export interface FixedPiece {
    key: string;
    /** Its text, `\n` line ends. Display only: a save writes the file's own bytes. */
    raw: string;
}

/** A whole what-if. `name` is empty on a seed: naming it is the Save As dialog's job. */
export interface Scenario {
    name: string;
    created: ISODate | null;
    updated: ISODate | null;
    lines: ScenarioLine[];
    events: ScenarioEvent[];
    /** `; cash:` — the scenario's default counter-account, or `null`. */
    cash: string | null;
    /** The scenario file's `= QUERY` auto-posting rules, applied to every projected transaction. */
    autoRules: AutoRule[];
    /**
     * The account types the scenario FILE itself declares (`account hmrc:paye  ; type: L`); empty for a seed.
     * The engine read every sign it served — a rule form's percentages, a line's section — with these winning
     * over the main journal's, so they go back with the scenario and the engine reads edits the same way.
     * Optional so a scenario built here (or by an older engine) needs none.
     */
    accountTypes?: Readonly<Record<string, AccountType>>;
    /**
     * What the scenario FILE declares for itself, as hledger text: its `account` directives, its `commodity`
     * formats and its `decimal-mark`; empty for a seed. Opaque here and never edited: it goes back with the
     * scenario, so a run, a render and a Save as read the entries the way the file does.
     * Optional so a scenario built here needs none.
     */
    declarations?: string;
    /**
     * The file's pieces, top to bottom: the list editor's order.
     * The engine always sends a complete one (a seed's is derived), and every
     * save and run sends it back (`scenarioToWire`).
     */
    layout: LayoutItem[];
    /** The free-standing comment pieces, in file order. */
    comments: ScenarioComment[];
    /** The file text this scenario does not model, in file order. */
    fixed: FixedPiece[];
}

/**
 * One `= QUERY` auto-posting rule.
 *
 * `raw` is the fact for a rule nobody has touched: it goes back as it came, so
 * the file keeps its bytes. Once `edited`, the FORM is what is sent, and the
 * engine renders it. `form` is `null` for a rule the editor cannot state —
 * shown raw and locked.
 */
export interface AutoRule {
    /** The whole block as the file writes it, each line ending in a newline. Empty for a rule added here. */
    raw: string;
    /** The query, as written. */
    query: string;
    /** Why the rule never fires, or `null` when it does. */
    unsupported: string | null;
    /** The rule as a form, or `null` when the form cannot state it. */
    form: AutoRuleForm | null;
    /** Its position among the file's `=` blocks, or `null` for a rule the file does not hold yet. A save rewrites that block. */
    block: number | null;
    /** Its layout key: `auto:B` as read, `auto:off:K` for a commented-out one; `""` for a rule added here. */
    key: string;
    /** UI-only: the form was edited (or the rule added) here, so the form, not `raw`, is sent. Never on the wire. */
    edited?: boolean;
}

/** An opening balance and each bucket's closing balance. `opening` is a real figure from the journal. */
export interface BalanceSeries {
    opening: MixedAmount;
    values: MixedAmount[];
    /** The REAL closing balance at the end of each lookback period, oldest → newest; empty with no lookback. */
    history: MixedAmount[];
}

/** Where the cash crosses zero. `label` is the engine's, so a sentence never has to index back into `buckets`. */
export interface Runway {
    /** 0-based index into `Projection.buckets`. */
    bucket: number;
    /** The bucket's human label ("Mar 2028"). */
    label: string;
    /** The bucket's LAST day — the date the closing balance is negative as of. */
    date: ISODate;
    /** Whole periods from the start of the projection (`bucket + 1`). */
    periods: number;
}

/**
 * What one asset row did, attributed back to the row.
 *
 * The Balance column's source and the net-worth tab's breakdown. Both need a
 * figure the SCENARIO does not carry — an opening balance is not part of a
 * what-if — and both have to agree with the curve beside them, so both come
 * from the walk that drew the curve rather than from a balance-sheet report read
 * alongside it. Keyed by `group`, which is the row's source rule.
 *
 * A row the engine refused to model (a non-asset account) is ABSENT here and
 * present in `warnings`: it contributed nothing, and reporting a balance beside
 * it would say it had been modelled.
 */
export interface AssetRow {
    /** The `ScenarioLine.group` this was placed from. */
    group: string;
    account: string;
    /** The journal's own SUBTREE balance for that account, as of today. The greyed figure. */
    journalOpening: MixedAmount;
    /** What the row actually compounded from: the `opening` override, or `journalOpening`. */
    opening: MixedAmount;
    /** Total appreciation over the span. Never a contribution, never the override's adjustment. */
    growth: MixedAmount;
}

/**
 * The accounts the engine books to where the scenario names none — what the
 * table shows GREYED until the user types over it.
 */
export interface ForecastDefaults {
    /** What a scenario with no `cash:` header falls back to: the cash control's greyed value. */
    cash: string;
    /** The gains account of an asset row that names none. */
    gains: string;
    /** `ScenarioLine.group` → the default counter-account of that rule's counter-less lines. */
    lines: ReadonlyMap<string, string>;
    /** `ScenarioEvent.id` → its default counter-account, for events that name none. */
    events: ReadonlyMap<string, string>;
}

/**
 * How a projected flow departs from the account's own recent history:
 * `high` is at least three times the usual monthly figure, `low` at most a
 * third of it, and `reversed` moves the opposite way to everything the account
 * did over those months. `doubled` is under three times but made of two or
 * more rules that EACH move at least three quarters of the usual figure on
 * their own: a rule copied, or a seeded rule left in beside a hand-written
 * one, which reads about twice the history and is too small for `high`.
 */
export type UnusualKind = "high" | "low" | "reversed" | "doubled";
export const UNUSUAL_KINDS: readonly UnusualKind[] = ["high", "low", "reversed", "doubled"];

/**
 * One account whose projected monthly flow is far from what the journal did
 * over the months before the cutoff: the engine's catch for an extra zero, a
 * dropped digit, a yearly amount on a monthly rule, or income written with the
 * wrong sign. Recurring rules only; one-offs, asset rows and automatic postings
 * are never checked, and an account with no history in the commodity is not
 * flagged.
 *
 * Both figures are MONTHLY and carry the journal's own sign, in one direction:
 * the positive or the negative postings, never their net, so a credit card's
 * payments are compared with its past payments rather than with its net change.
 */
export interface UnusualAmount {
    /** The account the check ran on: one a recurring line or explicit counter names, read with its subaccounts. */
    account: string;
    commodity: string;
    kind: UnusualKind;
    /** What the scenario's recurring lines move through `account` per month, at their nominal frequency. */
    projected: Dec;
    /** The account's monthly average over `months`, same direction as `projected`; the opposite direction for `reversed`. */
    usual: Dec;
    /** How many whole months of history before the cutoff were averaged. */
    months: number;
    /** The rules (`ScenarioLine.group`) whose lines make up `projected`. */
    groups: readonly string[];
}

/**
 * One recurring line's rate, as the engine counts it: how many times its
 * period fires in a year and what that comes to a month. What the list shows
 * beside a rule that is not monthly (`≈ $2,166.67/mo` for `every 2 weeks`),
 * because "every 2 weeks" and "every 15th day of month" are the engine's to
 * expand, not the client's.
 *
 * Sent for every recurring FLOW line of the active scenario (a monthly one
 * too: `firesPerYear` 12), never for a one-off, an asset row, an `=` rule or a
 * disabled entry.
 */
export interface LineRate {
    /** The line's rule (`ScenarioLine.group`). */
    group: string;
    /**
     * The line (`ScenarioLine.id`). With `group`, unique for every rule
     * Ledgeline writes; a hand-written block that tags two of its postings
     * with one `; line:` id gets two rates under one pair.
     */
    line: string;
    /**
     * The times the period fires in the twelve months after it starts mattering
     * (the cutoff, or its own `from` if later), its `to` ignored, the first day
     * not counted: `weekly` 52, `every 2 weeks` 26, `monthly` 12, `quarterly` 4,
     * `yearly` 1.
     */
    firesPerYear: number;
    /** The line's base amount (growth ignored) × `firesPerYear` / 12, in its own commodity and sign, rounded to the commodity's display precision. */
    perMonth: Dec;
}

/**
 * The answer.
 *
 * Two kinds of column: `buckets`, `cash` and `runway` cover the FORECAST
 * periods only, while the three statements cover the lookback's full actual
 * periods and then the forecast. `projectedFrom` is the first forecast column's
 * index in the statements — where the actuals/projected divider is drawn.
 */
export interface Projection {
    /** Forecast bucket keys, oldest → newest. */
    buckets: string[];
    /** The full ACTUAL periods the statements show before the forecast. */
    lookback: string[];
    /** The cutoff: the first projected day. Actuals are strictly before it. */
    actualsEnd: ISODate;
    /** The first forecast column's index in the statements (`lookback.length`). */
    projectedFrom: number;
    cash: BalanceSeries;
    runway: Runway | null;
    /** One entry per asset row the engine modelled, in scenario order. `[]` when there are none. */
    assets: AssetRow[];
    /** Everything the projection could not do. A dropped line always says so here. */
    warnings: string[];
    balanceSheet: BalanceSheetColumns;
    /** Interval mode: one column per lookback and forecast period, plus the Total. */
    incomeStatement: IncomeStatementReport;
    cashFlow: CashFlowStatement;
    defaults: ForecastDefaults;
    /** Accounts whose projected monthly flow is far from their recent history. `[]` when none; always sent. */
    unusual: readonly UnusualAmount[];
    /** Every recurring flow line's rate, in scenario order. `[]` when there are none; always sent. */
    rates: readonly LineRate[];
    /** Every account per column, each section read its own way, when the run asked for it; null otherwise. */
    accounts: AccountReport | null;
    /** The generated transactions, when the run asked for them; null otherwise. */
    journal: ForecastJournal | null;
    /** Compare vs actuals, when the run asked for it; null otherwise. With it, `accounts` and `journal` above are null and this carries them. */
    compare: Comparison | null;
}

/** The runway's two series over the actual periods. */
export interface CompareCash {
    /** Real cash the day before the first actual day. */
    opening: MixedAmount;
    /** Real closing cash per actual period (the forward run's `cash.history`). */
    actual: MixedAmount[];
    /** Closing cash per period as projected on the first actual day. */
    projected: MixedAmount[];
}

/**
 * Compare vs actuals: the N actual periods, then the same periods as
 * the scenario on screen would have projected them on their first day. Every
 * statement holds `2 × columns` columns, the actual block first; the
 * as-projected block's keys are prefixed `projected:` (labels and dates are
 * the actual block's). Their Total-like fields span both blocks and mean
 * nothing, so no reading shows them.
 */
export interface Comparison {
    /** The first actual day: where the projection is made from. */
    from: ISODate;
    /** The forward run's cutoff; the window ends the day before. */
    actualsEnd: ISODate;
    /** N, the actual periods compared. */
    columns: number;
    cash: CompareCash;
    balanceSheet: BalanceSheetColumns;
    incomeStatement: IncomeStatementReport;
    cashFlow: CashFlowStatement;
    /** Both blocks of the Accounts reading, when the run asked for it. */
    accounts: AccountReport | null;
    /** The as-projected run's generated transactions, when the run asked for them. */
    journal: ForecastJournal | null;
    /** The as-projected run's warnings the forward run does not already hold. */
    warnings: string[];
}

/** What the run is asked to compute beyond the four readings every run carries. */
export interface AccountsRequest {
    /** Rows for declared and known accounts with nothing in any column (`-E --declared`). */
    empty: boolean;
}

/** The part of a scenario one generated transaction came from: a rule's `group`, an event's `id`, or an asset row's `group`. */
export interface ForecastOrigin {
    kind: "rule" | "event" | "growth";
    key: string;
}

export const FORECAST_ORIGIN_KINDS: readonly ForecastOrigin["kind"][] = ["rule", "event", "growth"];

/** One generated transaction, in the journal view's own domain shape. */
export interface ForecastEntry {
    origin: ForecastOrigin;
    txn: Transaction;
    /** Lowercase search text from the engine (core's `haystack`), the same text the Journal tab's plain-text search reads. */
    haystack: string;
}

/** The forecast journal: generated transactions only, date-ascending, capped by the engine. */
export interface ForecastJournal {
    /** How many the forecast generated, before the cap. */
    total: number;
    entries: ForecastEntry[];
    /** Whether `entries` stops short of `total`. */
    truncated: boolean;
}

// ---------------------------------------------------------------------------
// Scenario FILES
//
// A scenario lives in an ordinary journal file that nothing includes, so it can
// be edited, diffed, committed and read by hledger itself. These types are the
// picker's and the Save As dialog's; the scenario inside is the same `Scenario`
// the seed and the run already use.
// ---------------------------------------------------------------------------

/** One `*.journal` file the engine found beside the open journal. */
export interface ProjectionFile {
    /** The file's path relative to the journal directory. The only handle there is — never an absolute path. */
    id: string;
    /** The display fallback, from the filename, when the file has no `; projection:` name. */
    label: string;
    /** `; projection: <name>`, for a `projection-*.journal` that has one. Null otherwise. */
    name: string | null;
    created: ISODate | null;
    updated: ISODate | null;
    /** Whether this is a `projection-*.journal` — the group the picker shows first. */
    isProjection: boolean;
    sizeBytes: number;
    /**
     * Whether saving over it could succeed.
     *
     * False for a file the main journal includes: the
     * Projections tab never writes to a plan of record, so the picker offers it
     * for LOADING and refuses to Save over it rather than letting the engine
     * refuse after the fact.
     */
    writable: boolean;
    /**
     * `; default-scenario: true` in the header — the raw marker.
     * Always false for a file whose header the engine does not read (any file
     * that is not a `projection-*.journal`), and for an engine that predates
     * the marker (`ProjectionIndex.defaultSupported` is then false).
     */
    isDefault: boolean;
}

/** `GET /api/projections` — the picker's list. */
export interface ProjectionIndex {
    /** The journal directory's own final component, for a heading. Never a path. */
    rootLabel: string;
    /** Whether this server has an editor bound at all. False means every save is a 501. */
    editable: boolean;
    /** A scan cap was hit and the list is a subset. Shown, so a missing file is never a silent one. */
    truncated: boolean;
    files: ProjectionFile[];
    /** The directories that hold a journal, relative, `""` for the root — what Save As offers instead of a free-text path. */
    directories: string[];
    warnings: string[];
    /**
     * Whether this engine knows the default marker: false when
     * the listing's files carry no `isDefault`, which is an older engine. The
     * star and the Settings control are hidden then, so a `PUT
     * /api/projections/default` is never sent to an engine that would read it
     * as a file id.
     */
    defaultSupported: boolean;
}

/** `POST /api/projections/render` — one entry's exact text, as a save would write it. */
export interface RenderedEntry {
    /** The attached comment, then the block (commented out when disabled) or comment; `\n` line ends, no header. */
    text: string;
}

/** `GET`/`PUT /api/projections/{*id}` — one file, read as a scenario. */
export interface ScenarioFile {
    id: string;
    label: string;
    /**
     * The optimistic-concurrency token, over the file's raw bytes. Sent back
     * with a save; a mismatch is a 409 and nothing is written.
     */
    revision: string;
    /** See `ProjectionFile.writable`. */
    writable: boolean;
    /** Whether the file's header marks it as the default. Output only: a save never sends it. */
    isDefault: boolean;
    scenario: Scenario;
}

/** One file `PUT /api/projections/default` rewrote. */
export interface DefaultChangedFile {
    id: string;
    /** The file's revision before the write. A client holding exactly this one moves to `after`. */
    before: string;
    /** The revision of what is on disk now. */
    after: string;
    /** Whether the file is now marked. */
    isDefault: boolean;
}

/** `PUT /api/projections/default` — every file it changed; empty for a no-op. */
export interface DefaultChange {
    changed: DefaultChangedFile[];
}
