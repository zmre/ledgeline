//! The projections wire: run a what-if, seed one from the journal, and render
//! one entry of one.
//!
//! Three routes, and they differ in a way worth stating at the top:
//!
//! - `POST /api/projections/run` takes the WHOLE scenario in its body. That is
//!   the point: live editing has to
//!   project what is on screen, saved or not, and the exact `Dec` money math
//!   lives in the engine rather than being duplicated into TypeScript. The round
//!   trip is to localhost.
//! - `GET /api/projections/seed` reads the journal and answers with a starting
//!   scenario — its `~` rules plus one monthly line per unbudgeted category.
//! - `POST /api/projections/render` answers one entry's exact
//!   text, as a save would write it: the editor's "Writes:" preview. Like
//!   `run`, it writes nothing, and it reads no file either.
//!
//! # The file's pieces
//!
//! A scenario travels with its LAYOUT: every piece of its file in order —
//! rules, one-offs, `=` rules, comments, and file text it does not model. A
//! commented-out ("disabled") entry is in `lines`/`events`/`autoRules` like any
//! other, and its layout item is the one place that says it is off; the engine
//! never runs one. A body WITHOUT a layout (every client from before layouts, the
//! FFI) has one derived at save by `legacy_layout`, which keeps every comment,
//! disabled entry and piece of file text where the file has it.
//!
//! # A `POST` that writes nothing
//!
//! This is the first native REPORT with a request body, and a body is the one
//! thing a query string cannot be trusted to bound for us. So: the route carries
//! its own [`MAX_BODY_BYTES`] limit, and the scenario's line, event and posting
//! counts are checked before anything reaches a `compute` slot. Every refusal is
//! a `400` naming the limit, because a caller who sent 10,000 lines needs to
//! know which number to look at.
//!
//! It still lives above the `route_layer` in `lib.rs`, with every other `/api`
//! route. It writes nothing, but it reads the user's journal, and a report of
//! their finances is not less private for being read-only.
//!
//! # Nulls, not omissions
//!
//! Unlike its neighbours, every optional field here serializes as `null` rather
//! than being skipped. A scenario is a round-trip shape — the client is handed
//! one and hands it back — and "the key is absent" versus "the key is null" is
//! exactly the distinction a hand-written decoder gets wrong. Present-and-null
//! is one rule instead of two.

use std::collections::BTreeMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use ledgeline_core::auto_balance::unbalanced_group;
use ledgeline_core::auto_form::{AutoRuleForm, form_from_rule, render as render_rule};
use ledgeline_core::decimal::MAX_PARSE_PLACES;
use ledgeline_core::import::quoted;
use ledgeline_core::model::AutoPostingRule;
use ledgeline_core::model::{
    AccountName, Amount, AmountStyle, Commodity, CommoditySide, PeriodSpec, Posting, ReadUnder,
};
use ledgeline_core::parse::{JournalStyles, parse_period_spec};
use ledgeline_core::projections::serialize::{
    ProjectionDoc, ScenarioRead, SerializeError, amount_annotation, annotated_on, attached_raw,
    check_layout, comment_raw, comment_style, comment_text, is_default_marked, legacy_layout,
    new_file_with_styles, read_scenario_file, render_entry, scenario_account_types,
    set_default_marker, write_scenario,
};
use ledgeline_core::projections::{
    AccountsOpts, AssetRow, BalanceSeries, CommentStyle, CounterDefaults, CreateRefusal,
    DEFAULT_LOOKBACK, Declarations, DiscoveredProjection, Discovery, FixedPiece, ForecastDefaults,
    ForecastOrigin, Growth, GrowthUnit, History, ItemKind, LayoutItem, LineRate, LineRole,
    LineSection, LineSource, ProjectedStatements, Projection, ProjectionPath, Runway, Scenario,
    ScenarioAutoRule, ScenarioComment, ScenarioEvent, ScenarioLine, SeedOpts, StatementOpts,
    Unusual, auto_rule_account_warnings, default_conflict, discover_in, forecast_cutoff,
    is_journal_name, label_for, latest_real_date, line_section, project_cached, projected_accounts,
    projected_income_statement, projected_statements, seed_scenario, upgrade_legacy_counters,
    virtual_posting,
};
use ledgeline_core::projections::{
    ComparedStatements, backtest_warnings, compared_accounts, compared_income_statement,
    compared_statements, project_backtest,
};
use ledgeline_core::reports::account_types::{AccountType, AccountTypes, parse_account_type_tag};
use ledgeline_core::reports::income_statement::{Columns, IncomeStatementReport};
use ledgeline_core::reports::periods::MAX_BUCKETS;
use ledgeline_core::reports::{
    BudgetOpts, Conversion, Converted, Interval, ReportError, Valuation, account_decls,
    declared_types, periods::bucket_label, pivot_balance_sheets, signed_entry,
};
use ledgeline_core::vault::{Revision, VaultError};
use ledgeline_core::view::rows::{Row, RowContext, haystack};
use ledgeline_core::view::wire::DeclaredStyles;
use ledgeline_core::{Dec, Fingerprint, Journal};
use serde::{Deserialize, Serialize};

use crate::auto_wire::{AutoRuleFormIn, WireAutoRuleForm, form_from_wire, rule_from_text};
use crate::edit_api::{WireDecIn, dec_from_wire, json_body};
use crate::error::{AppError, editing_disabled};
use crate::reports_api::{
    ConversionQuery, Window, WireAccountReport, WireBalanceSheetColumns, WireCashFlow, WireDec,
    WireIncomeStatementReport, WireMixed, checked_date, compute, parse_conversion, today_utc,
    wire_mixed,
};
use crate::security::no_store_json as no_store;
use crate::{AppState, JournalLocation, Snapshot};

// ===========================================================================
// Limits
// ===========================================================================

/// The largest `POST /api/projections/run` or `PUT /api/projections/{*id}` body
/// this server will read.
///
/// 256 KiB is roughly a thousand lines with generous account names and notes —
/// far past any scenario a human edits, and far short of what it costs to hold
/// while a `compute` slot is claimed. Enforced by axum's `DefaultBodyLimit` on
/// those two routes alone, the way `/api/import/stage` sets its own rather than
/// moving the global one; an over-limit body arrives as a `JsonRejection` and
/// [`json_body`] renders it as a `400`.
pub(crate) const MAX_BODY_BYTES: usize = 256 * 1024;

/// The most recurring lines one scenario may carry.
const MAX_LINES: usize = 1000;
/// The most dated events one scenario may carry.
const MAX_EVENTS: usize = 1000;
/// The most `=` auto-posting rules one scenario may carry.
const MAX_AUTO_RULES: usize = 200;
/// The most postings one event may carry.
///
/// The line and event counts alone do not bound the work: one event with a
/// hundred thousand postings is a single event. This is the third number the
/// body limit would otherwise be the only guard for.
const MAX_EVENT_POSTINGS: usize = 100;
/// The most free-standing comment pieces one scenario may carry.
const MAX_COMMENTS: usize = 1000;
/// The most pieces of file text one scenario may name.
const MAX_FIXED: usize = 1000;
/// The longest one comment may be, in bytes: a comment piece, an attached
/// comment, or a posting's, rule's or one-off's own comment.
const MAX_COMMENT_BYTES: usize = 64 * 1024;
/// The most layout items one scenario may carry: one per entry it can hold.
const MAX_LAYOUT_ITEMS: usize = MAX_LINES + MAX_EVENTS + MAX_AUTO_RULES + MAX_COMMENTS + MAX_FIXED;

/// The most generated transactions one run's `journal` carries.
///
/// The count is otherwise bounded only by lines × occurrences: a thousand
/// weekly lines over [`MAX_BUCKETS`] weeks is over a million. Five thousand is
/// two years of two hundred monthly rules, and a few megabytes at most. Past
/// it the earliest entries are kept and `truncated` says so.
pub(crate) const MAX_JOURNAL_ENTRIES: usize = 5000;

// ===========================================================================
// Wire — outbound
// ===========================================================================

/// A single-commodity amount.
///
/// `precision` travels because the projection engine rounds a growing amount
/// back to it at every step: a client that dropped it and sent the amount back
/// would get a different — and wrong — growth curve. It is the amount's DISPLAY
/// precision, which is not the same thing as `quantity.places` (a `$1,000`
/// written without cents has precision 0 and places 0; one written `$1,000.00`
/// has both at 2, and one computed as an average may have places 2 and
/// precision 0).
///
/// `annotation` is the amount's `{…}` lot and `@`/`@@` cost as the file writes
/// them (`{$250.00} @ $1.15`), absent when it has neither. A client keeps it
/// as it was given, opaque, and sends it back on the same amount: the run
/// projects the cost, the preview and a save write it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAmount {
    commodity: String,
    quantity: WireDec,
    precision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotation: Option<String>,
}

impl From<&Amount> for WireAmount {
    fn from(amount: &Amount) -> Self {
        Self {
            commodity: amount.commodity.0.clone(),
            quantity: WireDec::from(amount.quantity),
            precision: amount.style.precision,
            annotation: amount_annotation(amount),
        }
    }
}

/// A recurrence, in the readings a client needs.
///
/// `raw` is the round-trip field and the only one the server reads back;
/// `simple`, `base`, `from` and `to` are derived, and are here so the table can
/// show and re-bound a period without re-implementing hledger's grammar in
/// TypeScript.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireScenarioPeriod {
    /// The period expression exactly as it would be written in a journal.
    raw: String,
    /// `daily`…`yearly` when this steps by one of the five intervals, BOUNDED OR
    /// NOT (`monthly from 2026-11-01` is `monthly`), else `null`. The client
    /// rebuilds `raw` as `WORD [from D] [to D]`, so the bounds are not lost.
    simple: Option<&'static str>,
    /// When `simple` is `null` but the bounds can still be rewritten: the
    /// interval words as written (`every 15th day of month`), which the client
    /// rebuilds `raw` around. `null` when `simple` is set, and when the bounds
    /// cannot be rewritten (a one-off, or a recurrence this engine does not
    /// understand).
    base: Option<String>,
    /// The `from` date, ISO, or `null`.
    from: Option<String>,
    /// The `to` date, ISO and EXCLUSIVE as hledger writes it, or `null`.
    to: Option<String>,
}

impl From<&PeriodSpec> for WireScenarioPeriod {
    fn from(period: &PeriodSpec) -> Self {
        let simple = period
            .bounded_interval()
            .map(ledgeline_core::periodic::period_word);
        Self {
            raw: period.raw.clone(),
            simple,
            base: simple.is_none().then(|| period.interval_words()).flatten(),
            from: period.start.clone(),
            to: period.end.clone(),
        }
    }
}

/// A stepwise growth rate. `rate` is a FRACTION (`0.03`), never a percentage —
/// the `%` belongs to the file format and the UI.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireGrowth {
    rate: WireDec,
    /// `week` | `month` | `year`.
    unit: &'static str,
}

impl From<&Growth> for WireGrowth {
    fn from(growth: &Growth) -> Self {
        Self {
            rate: WireDec::from(growth.rate),
            unit: growth.unit.as_str(),
        }
    }
}

/// One recurring row of the what-if table.
///
/// # `role` is the asset/flow discriminator, and it is EXPLICIT
///
/// A client must never infer it from `account`. `assets:cash` appears on both
/// sides of one worked example — as the destination of a `$2M` raise
/// (a flow) and as a balance that compounds (an asset row) — so a reader that
/// guessed from the account's type would reclassify one of them on every round
/// trip. The field is always present outbound; absent inbound reads as `flow`,
/// which is what every body written before asset rows existed means.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireScenarioLine {
    /// The LOGICAL row. Two bounded segments of one step change share it.
    id: String,
    /// The SOURCE RULE. Every posting of one `~` block shares it, which is what
    /// the engine's cash and net-worth guards are scoped to.
    group: String,
    /// `flow` | `asset`.
    role: &'static str,
    account: String,
    /// For a flow, the amount that moves each period. For an ASSET row, the
    /// per-period CONTRIBUTION — zero when the balance only compounds.
    amount: WireAmount,
    period: WireScenarioPeriod,
    growth: Option<WireGrowth>,
    /// Asset rows only: an override of the journal's balance at the projection
    /// start. `null` — the normal case — means "use the journal's", and the
    /// table shows the journal's real figure greyed.
    opening: Option<WireAmount>,
    note: String,
    /// The account the line balances against, or `null` for a line from
    /// before counter-accounts were stored, whose default the engine picks
    /// and a save writes.
    counter: Option<String>,
    /// Asset rows only: the gains account, or `null` for the default.
    gains: Option<String>,
    /// `journal` (authored) | `unbudgeted` (estimated from history).
    source: &'static str,
    /// `income` | `expense` | `asset` | `oneoff` — the table section the
    /// line's role, period and account TYPE put it in
    /// ([`ledgeline_core::projections::line_section`]). A client shows a line
    /// here without carrying the rule; it only needs its own answer for an
    /// account the user is still typing.
    section: LineSection,
    /// The posting's own comment, Ledgeline's tags taken out, one line per
    /// `\n`; `""` for none.
    comment: String,
    /// The rule's header comment, as `comment`. Every line of one `group`
    /// carries the same one.
    rule_comment: String,
}

impl WireScenarioLine {
    fn new(line: &ScenarioLine, declared: &BTreeMap<String, AccountType>) -> Self {
        Self {
            section: line_section(line.role, &line.period.raw, &line.account.0, declared),
            id: line.id.clone(),
            group: line.group.clone(),
            role: line.role.as_str(),
            account: line.account.0.clone(),
            amount: WireAmount::from(&line.amount),
            period: WireScenarioPeriod::from(&line.period),
            growth: line.growth.as_ref().map(WireGrowth::from),
            opening: line.opening.as_ref().map(WireAmount::from),
            note: line.note.clone(),
            counter: line.counter.as_ref().map(|account| account.0.clone()),
            gains: line.gains.as_ref().map(|account| account.0.clone()),
            source: line.source.as_str(),
            comment: line.comment.clone(),
            rule_comment: line.rule_comment.clone(),
        }
    }
}

/// One account/amount pair of a dated event.
///
/// The model lets a posting hold several amounts (an inferred leg can be
/// mixed); the table's row is one account and one amount, so a multi-amount
/// posting is FLATTENED into one wire posting per amount. Nothing is lost — the
/// engine sums them either way — and the client never has to decide which of
/// two amounts its number box holds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireEventPosting {
    account: String,
    amount: WireAmount,
    /// The posting's own comment, on the first wire posting of a
    /// flattened multi-amount one; `""` for none.
    comment: String,
}

/// A dated one-off.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireScenarioEvent {
    id: String,
    date: String,
    description: String,
    postings: Vec<WireEventPosting>,
    /// The account the event balances against, or `null`.
    counter: Option<String>,
    /// The block's header comment; `""` for none.
    comment: String,
}

impl From<&ScenarioEvent> for WireScenarioEvent {
    fn from(event: &ScenarioEvent) -> Self {
        Self {
            id: event.id.clone(),
            date: event.date.clone(),
            description: event.description.clone(),
            postings: event
                .postings
                .iter()
                .enumerate()
                .flat_map(|(index, posting)| {
                    posting
                        .amounts
                        .iter()
                        .enumerate()
                        .map(move |(at, amount)| WireEventPosting {
                            account: posting.account.0.clone(),
                            amount: WireAmount::from(amount),
                            // A save writes a posting's comment once, on its
                            // first amount, so that is where it travels.
                            comment: match at {
                                0 => event
                                    .posting_comments
                                    .get(index)
                                    .cloned()
                                    .unwrap_or_default(),
                                _ => String::new(),
                            },
                        })
                })
                .collect(),
            counter: event.counter.as_ref().map(|account| account.0.clone()),
            comment: event.comment.clone(),
        }
    }
}

/// A whole what-if.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireScenario {
    /// The display name. Empty for a seed: naming it is the Save As dialog's
    /// job, and a placeholder here would become a filename nobody chose.
    name: String,
    created: Option<String>,
    updated: Option<String>,
    lines: Vec<WireScenarioLine>,
    events: Vec<WireScenarioEvent>,
    /// `; cash:` — the scenario's default counter-account, or `null`.
    cash: Option<String>,
    /// The scenario file's `= QUERY` auto-posting rules, in file order.
    auto_rules: Vec<WireAutoRule>,
    /// The account types the scenario FILE itself declares (`account
    /// hmrc:paye  ; type: L`), by [`AccountType::code`]; empty for a seed.
    /// Every sign here — a rule form's percentages, a line's section — was
    /// read under the main journal's types with these winning, so a client
    /// hands them back for the engine to read its edits the same way.
    account_types: BTreeMap<String, &'static str>,
    /// What the file declares for itself, as hledger text: its `account`
    /// directives the main journal doesn't repeat, its `commodity` and `D`
    /// formats and its `decimal-mark` ([`Declarations::text`]). Opaque to a
    /// client, which hands it back so a run, a render and a Save as read the
    /// scenario under them as this read did. Empty for a seed.
    declarations: String,
    /// The file's pieces, top to bottom: every line group,
    /// one-off, `=` rule, comment and piece of file text, each exactly once.
    /// A seed's is derived (every entry new, in seed order).
    ///
    /// A DISABLED (commented-out) entry is in `lines`/`events`/`autoRules`
    /// like any other; its item here is the one place that says it is off.
    /// The engine never runs one.
    layout: Vec<WireLayoutItem>,
    /// The free-standing comment pieces, in file order.
    comments: Vec<WireComment>,
    /// The file text this scenario does not model, in file order. Read-only:
    /// a save takes these bytes from the file, never from a client.
    fixed: Vec<WireFixed>,
}

/// One piece of a scenario file, in file order.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireLayoutItem {
    /// `rule` | `event` | `auto` | `comment` | `fixed`.
    kind: &'static str,
    /// Rule: its lines' `group`. Event: its `id`. Auto: its `key`. Comment
    /// and fixed: theirs.
    key: String,
    /// The piece of the file it was read from, or `null` for a new one (a
    /// seed's). A save uses it to keep the piece's bytes; it is a hint, and a
    /// stale one costs byte preservation, never correctness.
    origin: Option<usize>,
    /// Commented out. Only ever true for a rule, a one-off or an
    /// `=` rule.
    disabled: bool,
    /// The comment attached directly above the entry, exactly as the file
    /// states it (prefixes included, `\n` line ends); `""` for none.
    attached: String,
    /// The piece's exact text, attached comment included, `\n` line ends:
    /// what a save writes while the entry is unchanged. `""` for a new one.
    raw: String,
}

impl WireLayoutItem {
    fn new(item: &LayoutItem, piece_texts: &[String]) -> Self {
        Self {
            kind: item.kind.as_str(),
            key: item.key.clone(),
            origin: item.origin,
            disabled: item.disabled,
            attached: item.attached.clone(),
            raw: item
                .origin
                .and_then(|origin| piece_texts.get(origin))
                .cloned()
                .unwrap_or_default(),
        }
    }
}

/// A free-standing comment piece.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireComment {
    key: String,
    /// `note` | `section` | `block`.
    style: &'static str,
    /// The text exactly as the file states it, prefixes included, `\n` line
    /// ends. Handed back unchanged, it keeps the piece's bytes.
    raw: String,
    /// The display form: prefixes stripped, and a section's divider lines
    /// dropped. A `block` shows verbatim. Derived; never read back.
    text: String,
}

impl From<&ScenarioComment> for WireComment {
    fn from(comment: &ScenarioComment) -> Self {
        Self {
            key: comment.key.clone(),
            style: comment.style.as_str(),
            raw: comment.raw.clone(),
            text: comment_text(comment.style, &comment.raw),
        }
    }
}

/// File text a scenario carries but does not model (`account`, `commodity`,
/// transactions, `include` …). Display only.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFixed {
    key: String,
    /// Its text, `\n` line ends.
    raw: String,
}

impl From<&FixedPiece> for WireFixed {
    fn from(fixed: &FixedPiece) -> Self {
        Self {
            key: fixed.key.clone(),
            raw: fixed.raw.clone(),
        }
    }
}

/// One `= QUERY` auto-posting rule, as the file writes it.
///
/// `raw` is the fact. `query` and `unsupported` are here so a client can list
/// the rule without re-implementing hledger's query grammar, `form` so it can
/// edit one, and `block` so a save rewrites the block the
/// rule came from. Every field is present; the optional ones
/// are `null`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAutoRule {
    /// The whole block, `=` line through its last posting, each line ending
    /// in `\n`.
    raw: String,
    /// The query, as written.
    query: String,
    /// Why the rule never fires, or `null` when it does.
    unsupported: Option<String>,
    /// The rule as the editor's form, or `null` when the form cannot state it
    /// — the client then shows `raw`, locked.
    form: Option<WireAutoRuleForm>,
    /// Its position among the scenario file's own `=` blocks, or `null` for a
    /// rule the file does not hold yet (a seed's) or holds commented out.
    block: Option<usize>,
    /// Its layout key: `auto:B` for the file's Bth active `=`
    /// block, `auto:off:K` for its Kth commented-out one.
    key: String,
}

impl WireAutoRule {
    fn new(rule: &ScenarioAutoRule, types: &AccountTypes) -> Self {
        Self {
            raw: rule.rule.raw.clone(),
            query: rule.rule.query.raw().to_string(),
            unsupported: rule.rule.unsupported().map(ToString::to_string),
            form: form_from_rule(&rule.rule, types)
                .as_ref()
                .map(WireAutoRuleForm::from),
            block: rule.block,
            key: rule.key.clone(),
        }
    }
}

impl WireScenario {
    /// `declared` is the main `journal`'s account types; everything is read
    /// under them and the scenario file's own merged. `piece_texts` is each of
    /// the file's pieces' text, for the layout's `raw`; empty for a seed.
    ///
    /// A scenario with no layout (a seed) is sent with the one a save would
    /// derive for it ([`legacy_layout`] over an empty document), so a client
    /// is always handed a complete layout.
    fn new(
        scenario: &Scenario,
        journal: &Journal,
        declared: &BTreeMap<String, AccountType>,
        piece_texts: &[String],
    ) -> Self {
        let declared = scenario_account_types(declared, &scenario.declares.types());
        let declares = scenario
            .declares
            .beyond(&journal.accounts, !scenario.auto_rules.is_empty());
        let derived;
        let scenario = if scenario.layout.is_empty() {
            derived = legacy_layout(&ProjectionDoc::empty(&declared), scenario);
            &derived
        } else {
            scenario
        };
        Self {
            name: scenario.name.clone(),
            created: scenario.created.clone(),
            updated: scenario.updated.clone(),
            lines: scenario
                .lines
                .iter()
                .map(|line| WireScenarioLine::new(line, &declared))
                .collect(),
            events: scenario
                .events
                .iter()
                .map(WireScenarioEvent::from)
                .collect(),
            cash: scenario.cash.as_ref().map(|account| account.0.clone()),
            auto_rules: {
                let types = AccountTypes::from_declared(declared);
                scenario
                    .auto_rules
                    .iter()
                    .map(|rule| WireAutoRule::new(rule, &types))
                    .collect()
            },
            account_types: declares
                .types()
                .iter()
                .map(|(account, ty)| (account.clone(), ty.code()))
                .collect(),
            declarations: declares.text(),
            layout: scenario
                .layout
                .iter()
                .map(|item| WireLayoutItem::new(item, piece_texts))
                .collect(),
            comments: scenario.comments.iter().map(WireComment::from).collect(),
            fixed: scenario.fixed.iter().map(WireFixed::from).collect(),
        }
    }

    /// The scenario file `text` (named `source_name`, displayed as
    /// `fallback_name` when it has no `; projection:` marker), read under the
    /// main `journal`'s `declared` account types and its commodity styles, as
    /// served: `$11,344` is eleven thousand under `commodity $1,000.00`.
    fn read(
        text: &str,
        source_name: &str,
        fallback_name: &str,
        declared: &BTreeMap<String, AccountType>,
        journal: &Journal,
    ) -> Result<Self, SerializeError> {
        let inherited = &journal.commodity_styles;
        let ScenarioRead {
            scenario,
            piece_texts,
        } = read_scenario_file(text, source_name, fallback_name, declared, inherited)?;
        Ok(Self::new(&scenario, journal, declared, &piece_texts))
    }
}

/// An opening balance and each bucket's closing balance.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBalanceSeries {
    /// The real balance the day before the cutoff, before any projected flow.
    opening: WireMixed,
    /// One closing balance per bucket, oldest → newest.
    values: Vec<WireMixed>,
    /// The REAL closing balance at the end of each lookback period, oldest →
    /// newest — the actuals a chart draws before the forecast. Empty with no
    /// lookback.
    history: Vec<WireMixed>,
}

impl From<&BalanceSeries> for WireBalanceSeries {
    fn from(series: &BalanceSeries) -> Self {
        Self {
            opening: wire_mixed(&series.opening),
            values: series.values.iter().map(wire_mixed).collect(),
            history: series.history.iter().map(wire_mixed).collect(),
        }
    }
}

/// Where the cash crosses zero.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRunway {
    /// 0-based index into `buckets`.
    bucket: usize,
    /// That bucket's human label (`Mar 2028`).
    label: String,
    /// The bucket's last day — the date the closing balance is negative as of.
    date: String,
    /// Whole periods from the start of the projection (`bucket + 1`).
    periods: usize,
}

/// What one asset row did, attributed back to the row.
///
/// The Balance column's source, and the net-worth tab's breakdown. Both need a
/// figure the scenario does not carry — an opening balance is not part of a
/// what-if — and both must agree with the curve beside them, so the figure comes
/// from the walk that drew the curve rather than from a second report read
/// alongside it.
///
/// Keyed by `group`, the source rule, which is unique per row segment and is
/// already on the row a client is rendering. A row the engine refused to model
/// is ABSENT here and present in `warnings`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAssetRow {
    /// The `group` of the scenario line this was placed from.
    group: String,
    account: String,
    /// The journal's own SUBTREE balance for that account as of the request's
    /// `asOf`, valued the way the opening net worth is. What the table greys out.
    journal_opening: WireMixed,
    /// The balance the row actually compounded from — the `opening` override
    /// when there is one, else `journalOpening`.
    opening: WireMixed,
    /// Total appreciation over the span. Never a contribution, and never the
    /// override's one-off adjustment.
    growth: WireMixed,
}

impl From<&AssetRow> for WireAssetRow {
    fn from(row: &AssetRow) -> Self {
        Self {
            group: row.group.clone(),
            account: row.account.clone(),
            journal_opening: wire_mixed(&row.journal_opening),
            opening: wire_mixed(&row.opening),
            growth: wire_mixed(&row.growth),
        }
    }
}

/// The accounts the expansion books to where the scenario names none — what
/// the what-if table shows greyed until the user overrides it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireForecastDefaults {
    /// The journal's own default counter-account: what a scenario with no
    /// `; cash:` header falls back to. The `cash` control's greyed value.
    cash: String,
    /// The gains account of an asset row that names none.
    gains: String,
    /// `group` → the default counter-account of that rule's counter-less
    /// lines. Only rules with at least one such line appear.
    lines: BTreeMap<String, String>,
    /// Event `id` → its default counter-account, for events that name none.
    events: BTreeMap<String, String>,
}

impl From<&ForecastDefaults> for WireForecastDefaults {
    fn from(defaults: &ForecastDefaults) -> Self {
        let names = |map: &BTreeMap<String, AccountName>| {
            map.iter()
                .map(|(key, account)| (key.clone(), account.0.clone()))
                .collect()
        };
        Self {
            cash: defaults.cash.0.clone(),
            gains: defaults.gains.0.clone(),
            lines: names(&defaults.lines),
            events: names(&defaults.events),
        }
    }
}

/// One account whose projected monthly flow is far from its recent history:
/// the engine's catch for an extra zero, a dropped digit, a yearly amount on a
/// monthly rule, income with an expense's sign, or a rule written twice.
///
/// Both figures are monthly, in the journal's own sign and in one direction of
/// the account's flows (never their net), rounded to the commodity's display
/// precision.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireUnusual {
    /// The account checked, read with its subaccounts.
    account: String,
    commodity: String,
    /// `high` | `low` | `reversed` | `doubled`.
    kind: &'static str,
    /// What the scenario's recurring lines move through `account` a month.
    projected: WireDec,
    /// The account's monthly average over `months`, in `projected`'s
    /// direction; the opposite direction for `reversed`.
    usual: WireDec,
    /// The whole months of history averaged.
    months: u32,
    /// The rules (`ScenarioLine.group`) whose lines make up `projected`, all
    /// of them, sorted.
    groups: Vec<String>,
}

impl From<&Unusual> for WireUnusual {
    fn from(unusual: &Unusual) -> Self {
        Self {
            account: unusual.account.clone(),
            commodity: unusual.commodity.0.clone(),
            kind: unusual.kind.as_str(),
            projected: WireDec::from(unusual.projected),
            usual: WireDec::from(unusual.usual),
            months: unusual.months,
            groups: unusual.groups.clone(),
        }
    }
}

/// One recurring line's nominal rate: how many times its period fires in a
/// year and what that comes to a month, which the list shows beside a rule
/// that is not monthly. Only the engine expands `every 2 weeks`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireLineRate {
    /// The line's rule (`ScenarioLine.group`).
    group: String,
    /// The line (`ScenarioLine.id`).
    line: String,
    /// `weekly` 52, `every 2 weeks` 26, `monthly` 12, `yearly` 1.
    fires_per_year: u32,
    /// The base amount × `firesPerYear` / 12, growth ignored, in the line's
    /// own commodity and sign, at the commodity's display precision.
    per_month: WireDec,
}

impl From<&LineRate> for WireLineRate {
    fn from(rate: &LineRate) -> Self {
        Self {
            group: rate.group.clone(),
            line: rate.line.clone(),
            fires_per_year: rate.fires_per_year,
            per_month: WireDec::from(rate.per_month),
        }
    }
}

/// Which part of the scenario produced a generated transaction.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOrigin {
    /// `rule` (a `~` rule's lines), `event` (a dated event) or `growth` (an
    /// asset row's appreciation).
    kind: &'static str,
    /// The rule's or asset row's `group`, or the event's `id`: keys the
    /// scenario on the wire already carries.
    key: String,
}

impl From<&ForecastOrigin> for WireOrigin {
    fn from(origin: &ForecastOrigin) -> Self {
        let (kind, key) = match origin {
            ForecastOrigin::Rule(group) => ("rule", group),
            ForecastOrigin::Event(id) => ("event", id),
            ForecastOrigin::Growth(group) => ("growth", group),
        };
        Self {
            kind,
            key: key.clone(),
        }
    }
}

/// One generated transaction, in the journal view's own row shape: what
/// `hledger print --forecast tag:generated` prints, including its
/// `generated-transaction: ~ <period>` tag.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireForecastEntry {
    origin: WireOrigin,
    txn: Row<'static>,
    /// The lowercase text the Journal tab's search box matches against —
    /// [`haystack`], the same text the main journal's plain-text search
    /// reads, so a search finds the same things on both tabs.
    haystack: String,
}

/// The forecast journal: every generated transaction, date-ascending.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireForecastJournal {
    /// How many the forecast generated, before any cap.
    total: usize,
    /// At most [`MAX_JOURNAL_ENTRIES`], the earliest first.
    entries: Vec<WireForecastEntry>,
    /// Whether `entries` stops short of `total`.
    truncated: bool,
}

/// The answer.
///
/// Two kinds of column live here, and the difference is load-bearing:
///
/// - `buckets`, `cash` and `runway` cover the FORECAST periods only — the
///   runway counts from the cutoff;
/// - the three statements cover `lookback ++ buckets`: the full actual periods
///   before the cutoff, then the forecast. `projectedFrom` is the index of the
///   first forecast column in them (`lookback.len()`), which is where a client
///   draws the actuals/projected divider.
///
/// Net income and net worth are not series here any more: the income
/// statement's `netIncome` and the balance sheet's `netWorth` are, computed by
/// the same code as on the Reports tab.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireProjection {
    /// Forecast bucket keys, oldest → newest. The first starts at `actualsEnd`.
    buckets: Vec<String>,
    /// The full ACTUAL periods shown before the forecast, oldest → newest.
    lookback: Vec<String>,
    /// The cutoff: the first projected day. Actuals are
    /// everything strictly before it, and no real transaction on or after it
    /// is in any figure here.
    actuals_end: String,
    /// The index of the first forecast column in the statements' columns.
    projected_from: usize,
    cash: WireBalanceSeries,
    runway: Option<WireRunway>,
    /// One entry per asset row the walk modelled, in scenario order. `[]` for a
    /// scenario with no asset rows, and always present.
    assets: Vec<WireAssetRow>,
    /// Everything the projection could not do. Never empty silently: a dropped
    /// line always says so here.
    warnings: Vec<String>,
    /// The balance sheet at the end of every column, market-valued at its own
    /// end with the forecast's in-memory prices.
    balance_sheet: WireBalanceSheetColumns,
    /// The grouped income statement, one column per period plus the Total.
    income_statement: WireIncomeStatementReport,
    /// The statement of cash flows over the same columns.
    cash_flow: WireCashFlow,
    defaults: WireForecastDefaults,
    /// Accounts whose projected monthly flow is far from their recent
    /// history, sorted by account, commodity and kind. `[]` when nothing looks
    /// out of line, and always present.
    unusual: Vec<WireUnusual>,
    /// Every recurring flow line's rate, in scenario order: never a one-off,
    /// an asset row, an `=` rule or a disabled entry. `[]` when there are
    /// none, and always present.
    rates: Vec<WireLineRate>,
    /// Every account per column (`hledger balance`), when the request asked
    /// for it with `accounts`; `null` otherwise.
    accounts: Option<WireAccountReport>,
    /// The generated transactions, when the request asked with `journal`;
    /// `null` otherwise.
    journal: Option<WireForecastJournal>,
    /// Compare vs actuals, when the request asked with `compare`; `null`
    /// otherwise. With it, `accounts` and `journal` above are `null` and
    /// this block carries them.
    compare: Option<WireComparison>,
}

/// Compare vs actuals: the actual periods beside the scenario as projected on their
/// first day. Every statement holds `2 × columns` columns: the actual block,
/// then the as-projected block, whose keys are prefixed `projected:` (labels
/// and dates unchanged). Each is a valid report of its type; its Total-like
/// fields span both blocks and mean nothing, so no reading shows them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireComparison {
    /// `F`: the first actual day, the backtest's cutoff.
    from: String,
    /// `C`: the forward run's cutoff; the window ends the day before.
    actuals_end: String,
    /// `N`, the actual periods compared.
    columns: usize,
    cash: WireCompareCash,
    balance_sheet: WireBalanceSheetColumns,
    income_statement: WireIncomeStatementReport,
    cash_flow: WireCashFlow,
    /// The Accounts reading over both blocks, when `accounts` was asked.
    accounts: Option<WireAccountReport>,
    /// The BACKTEST's generated transactions, when `journal` was asked.
    journal: Option<WireForecastJournal>,
    /// The backtest's warnings the forward run's list does not already hold.
    warnings: Vec<String>,
}

/// The runway's two series over the actual periods.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCompareCash {
    /// Real cash the day before `from`.
    opening: WireMixed,
    /// Real closing cash per period: the forward run's `cash.history`.
    actual: Vec<WireMixed>,
    /// The backtest's closing cash per period.
    projected: Vec<WireMixed>,
}

/// The three official statements over `real ++ forecast`, on the wire.
///
/// Built by core's [`projected_statements`] from the snapshot's cached real
/// side plus this run's forecast — the same reports, figure for
/// figure and scale for scale, as the Reports tab's builders run over
/// `merged_transactions` / `merged_prices` ([`reference_statements`] is that
/// full scan, kept as the definition). The declarations are the journal's
/// [`StatementShape`] and [`CfTags::from_journal`], as the Reports handlers
/// read them.
///
/// Valued (balance sheet, income statement) at market in the projection's own
/// valuation commodity, each column at its own end, so a column past the last
/// real price reads the forecast's in-memory prices and the
/// balance sheet's valuation adjustment keeps it balanced.
///
/// [`reference_statements`]: ledgeline_core::projections::reference_statements
/// [`StatementShape`]: ledgeline_core::reports::StatementShape
/// [`CfTags::from_journal`]: ledgeline_core::reports::CfTags::from_journal
///
/// `names` are the journal's own `name:` tags, for the balance sheet's outline
/// labels.
fn wire_statements(
    statements: &ProjectedStatements,
    income_statement: &Converted<IncomeStatementReport<Columns>>,
    value: &'static str,
    names: &BTreeMap<String, String>,
) -> Result<
    (
        WireBalanceSheetColumns,
        WireIncomeStatementReport,
        WireCashFlow,
    ),
    ReportError,
> {
    Ok((
        WireBalanceSheetColumns::new(
            &pivot_balance_sheets(&statements.balance_sheet, names)?,
            &statements.spans,
            "market",
        ),
        WireIncomeStatementReport::columns(income_statement, value),
        WireCashFlow::from(&statements.cash_flow),
    ))
}

/// The Journal reading: the generated transactions only, in the journal
/// view's row shape, capped at [`MAX_JOURNAL_ENTRIES`].
fn forecast_journal(
    projection: &Projection,
    context: &RowContext<'_>,
    declared: &DeclaredStyles,
) -> WireForecastJournal {
    let forecast = &projection.forecast;
    let entries = forecast
        .txns
        .iter()
        .zip(&forecast.origins)
        .take(MAX_JOURNAL_ENTRIES)
        .map(|(txn, origin)| WireForecastEntry {
            origin: WireOrigin::from(origin),
            txn: context.row(txn, Vec::new()),
            haystack: haystack(txn, declared),
        })
        .collect();
    WireForecastJournal {
        total: forecast.txns.len(),
        entries,
        truncated: forecast.txns.len() > MAX_JOURNAL_ENTRIES,
    }
}

impl WireProjection {
    fn new(
        projection: &Projection,
        (balance_sheet, income_statement, cash_flow): (
            WireBalanceSheetColumns,
            WireIncomeStatementReport,
            WireCashFlow,
        ),
    ) -> Self {
        Self {
            buckets: projection.buckets.clone(),
            lookback: projection.lookback.clone(),
            actuals_end: projection.start.clone(),
            projected_from: projection.lookback.len(),
            cash: WireBalanceSeries::from(&projection.cash),
            runway: projection
                .runway
                .as_ref()
                .map(|runway| wire_runway(runway, &projection.buckets)),
            assets: projection.assets.iter().map(WireAssetRow::from).collect(),
            warnings: projection.warnings.clone(),
            balance_sheet,
            income_statement,
            cash_flow,
            defaults: WireForecastDefaults::from(&projection.forecast.defaults),
            unusual: projection.unusual.iter().map(WireUnusual::from).collect(),
            rates: projection.rates.iter().map(WireLineRate::from).collect(),
            accounts: None,
            journal: None,
            compare: None,
        }
    }
}

/// The joined statements, as one [`ProjectedStatements`] over `2N` columns.
fn compared_as_projected(compared: ComparedStatements) -> ProjectedStatements {
    ProjectedStatements {
        spans: compared.spans(),
        balance_sheet: compared.balance_sheet,
        income_statement: compared.income_statement,
        cash_flow: compared.cash_flow,
    }
}

fn wire_runway(runway: &Runway, buckets: &[String]) -> WireRunway {
    let key = buckets.get(runway.bucket).cloned().unwrap_or_default();
    WireRunway {
        bucket: runway.bucket,
        label: bucket_label(&key),
        date: runway.date.clone(),
        periods: runway.periods,
    }
}

// ===========================================================================
// Wire — inbound
// ===========================================================================

/// A single-commodity amount on the way in.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AmountIn {
    commodity: String,
    quantity: WireDecIn,
    /// Display precision. Absent means "as many places as the quantity has",
    /// which is what an amount typed straight into the table means.
    #[serde(default)]
    precision: Option<u32>,
    /// The amount's lot and cost, exactly as [`WireAmount::annotation`] served
    /// them. Read by the journal parser under the main journal's styles.
    #[serde(default)]
    annotation: Option<String>,
    /// The quantity `annotation` was served on, once an edit has moved the
    /// amount off it: a total cost (`@@`) or lot (`{{…}}`) then moves with
    /// the quantity at the same unit price ([`annotated_on`]). Absent: the
    /// annotation is on this amount's own quantity. Read only beside an
    /// `annotation`.
    #[serde(default)]
    annotated_quantity: Option<WireDecIn>,
}

/// A recurrence on the way in: `{"raw": "monthly from 2027-04-01"}`.
///
/// **The one type here without `deny_unknown_fields`, deliberately.**
/// [`WireScenarioPeriod`] goes out with four DERIVED fields beside `raw`, and a
/// client should be able to hand the object straight back rather than stripping
/// it first — so `simple`, `base`, `from` and `to` are accepted and dropped. Declaring
/// them as ignored fields would be the same contract spelled as dead code.
///
/// The server re-parses `raw` through the JOURNAL's own grammar
/// ([`parse_period_spec`]), which is what guarantees a projected line fires on
/// the days the same line fires on once it is saved to disk and read back. A
/// body with no `raw` at all is still a `400` (a missing required field), so
/// the typo this guard usually catches is still caught.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeriodIn {
    raw: String,
}

/// A growth rate on the way in. `rate` is a fraction; `unit` is
/// `week`|`month`|`year`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GrowthIn {
    rate: WireDecIn,
    unit: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScenarioLineIn {
    id: String,
    group: String,
    /// `flow` | `asset`. Absent reads as `flow`, so a body written before asset
    /// rows existed means exactly what it used to; an unrecognized value is a
    /// `400` rather than a silent fallback, because the two roles project
    /// entirely different numbers.
    #[serde(default)]
    role: Option<String>,
    account: String,
    amount: AmountIn,
    /// The MAGNITUDE the user typed, when this line was edited.
    ///
    /// Present: the server signs it by the account's TYPE — negative for
    /// revenue, as hledger writes income ([`signed_entry`]) — and it replaces
    /// `amount.quantity`; the commodity and precision still come from
    /// `amount`. A client therefore never carries the sign rule, and moving a
    /// line from `expenses:rent` to `income:rent` re-signs it here.
    ///
    /// Absent: `amount.quantity` is taken as already signed, exactly as every
    /// body written before this field existed meant — which is also how an
    /// unedited line keeps a deliberate sign the type rule would not give it
    /// (a refund written negative under an expense account).
    #[serde(default)]
    entry: Option<WireDecIn>,
    period: PeriodIn,
    #[serde(default)]
    growth: Option<GrowthIn>,
    /// Asset rows only; a flow line that carries one is a `400`, because it
    /// would be a field the engine reads from nowhere and the file cannot
    /// write.
    #[serde(default)]
    opening: Option<AmountIn>,
    #[serde(default)]
    note: String,
    /// The counter-account. Absent or `null` is a line from before
    /// counter-accounts were stored.
    #[serde(default)]
    counter: Option<String>,
    /// Asset rows only; a flow line that carries one is a `400`.
    #[serde(default)]
    gains: Option<String>,
    /// `journal` | `unbudgeted`. Absent reads as `journal`; an unrecognized
    /// value is a `400` rather than a silent fallback.
    #[serde(default)]
    source: Option<String>,
    /// The outbound line's derived `section`, accepted and DROPPED so a client
    /// can hand a line straight back — the same courtesy [`PeriodIn`] extends
    /// to `simple`/`from`/`to`. The server re-derives it; a section is never
    /// an instruction.
    #[serde(default, rename = "section")]
    _section: Option<serde::de::IgnoredAny>,
    /// The posting's own comment. Absent is none.
    #[serde(default)]
    comment: String,
    /// The rule's header comment; a save writes the first line's.
    #[serde(default)]
    rule_comment: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EventPostingIn {
    account: String,
    amount: AmountIn,
    /// The posting's own comment. Absent is none.
    #[serde(default)]
    comment: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScenarioEventIn {
    id: String,
    date: String,
    #[serde(default)]
    description: String,
    postings: Vec<EventPostingIn>,
    #[serde(default)]
    counter: Option<String>,
    /// The block's header comment. Absent is none.
    #[serde(default)]
    comment: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScenarioIn {
    #[serde(default)]
    name: String,
    #[serde(default)]
    created: Option<String>,
    #[serde(default)]
    updated: Option<String>,
    #[serde(default)]
    lines: Vec<ScenarioLineIn>,
    #[serde(default)]
    events: Vec<ScenarioEventIn>,
    #[serde(default)]
    cash: Option<String>,
    /// Optional, so a body written before rules travelled still decodes.
    #[serde(default)]
    auto_rules: Vec<AutoRuleIn>,
    /// [`WireScenario::account_types`], handed back. Optional, so a body
    /// written before they travelled still decodes (as the main journal's
    /// types alone). They only add to what `declarations` types.
    #[serde(default)]
    account_types: BTreeMap<String, String>,
    /// [`WireScenario::declarations`], handed back. Optional, so a scenario
    /// built from nothing needs none.
    #[serde(default)]
    declarations: String,
    /// The file's pieces in order. Absent or empty: the save
    /// derives one ([`legacy_layout`]), which keeps every comment, disabled
    /// entry and piece of file text where it is in the file — what every
    /// body from before layouts means.
    #[serde(default)]
    layout: Vec<LayoutItemIn>,
    /// The free-standing comment pieces the layout names.
    #[serde(default)]
    comments: Vec<CommentIn>,
    /// The file text the layout names, by key only.
    #[serde(default)]
    fixed: Vec<FixedIn>,
}

/// One layout item, inbound: [`WireLayoutItem`] handed back, with an edited
/// attached comment as `attachedText` in place of `attached`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LayoutItemIn {
    /// `rule` | `event` | `auto` | `comment` | `fixed`.
    kind: String,
    key: String,
    /// [`WireLayoutItem::origin`], handed back; `null` or absent for a new
    /// entry.
    #[serde(default)]
    origin: Option<usize>,
    #[serde(default)]
    disabled: bool,
    /// The attached comment exactly as it was handed out. At most one of
    /// this and `attachedText`; neither is none.
    #[serde(default)]
    attached: Option<String>,
    /// An EDITED attached comment, as display text without `; ` prefixes,
    /// which the engine writes `; ` + line.
    #[serde(default)]
    attached_text: Option<String>,
    /// [`WireLayoutItem::raw`], accepted and dropped so an item can be handed
    /// straight back: what a save writes is never the client's to say.
    #[serde(default, rename = "raw")]
    _raw: Option<serde::de::IgnoredAny>,
}

/// One free-standing comment, inbound: `{key, raw}` unchanged, or
/// `{key, style, text}` edited — one of `raw` and `text`, as an
/// [`AutoRuleIn`] carries one of `raw` and `form`. The outbound
/// [`WireComment`] handed straight back (`raw` with its derived `text`) is
/// the unchanged form too; `raw` with any OTHER text is refused, since it
/// cannot say which of the two the client means.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CommentIn {
    key: String,
    /// The text as it was handed out ([`WireComment::raw`]).
    #[serde(default)]
    raw: Option<String>,
    /// `note` | `section` | `block`. Required with `text`; with `raw`,
    /// optional, and it must be the style `raw` reads as.
    #[serde(default)]
    style: Option<String>,
    /// The edited display text, without prefixes (or a section's dividers).
    #[serde(default)]
    text: Option<String>,
    /// With `text`: the `raw` the comment was handed out with, whose dividers
    /// and framing an edited section keeps. Absent is a new comment.
    #[serde(default)]
    previous: Option<String>,
}

/// One piece of file text, inbound: its key and nothing else. Its bytes are
/// the file's; an echoed `raw` is accepted and dropped.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixedIn {
    key: String,
    #[serde(default, rename = "raw")]
    _raw: Option<serde::de::IgnoredAny>,
}

/// One `= QUERY` rule, inbound: its text (`raw`) or its form (`form`) —
/// exactly one of them — and the block it came from.
///
/// A body from before forms and blocks travelled (`{raw}` alone) still
/// decodes: an unchanged rule then claims the block holding its text.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutoRuleIn {
    #[serde(default)]
    raw: Option<String>,
    /// An edited rule, which the engine renders ([`render_rule`]) and then
    /// validates exactly as it validates `raw`.
    #[serde(default)]
    form: Option<AutoRuleFormIn>,
    /// [`WireAutoRule::block`], handed back.
    #[serde(default)]
    block: Option<usize>,
    /// [`WireAutoRule::key`], handed back. Absent or empty only in a body
    /// with no layout, which names no rule by key.
    #[serde(default)]
    key: Option<String>,
    /// The derived echoes a client hands back unchanged; ignored.
    #[serde(default)]
    #[allow(dead_code)]
    query: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    unsupported: Option<String>,
}

/// `POST /api/projections/run`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunRequest {
    scenario: ScenarioIn,
    /// The day opening balances are taken; the first projected bucket is the
    /// next WHOLE one after it. Defaults to today.
    #[serde(default)]
    as_of: Option<String>,
    #[serde(default)]
    interval: Option<String>,
    #[serde(default)]
    count: Option<usize>,
    /// How many full ACTUAL periods the statements show before the forecast.
    /// Default [`DEFAULT_LOOKBACK`]; `0` is allowed.
    #[serde(default)]
    lookback: Option<usize>,
    #[serde(default)]
    depth: Option<usize>,
    /// The Show in commodity: the balance sheet and cash are valued into it,
    /// and the income statement converts into it.
    #[serde(default)]
    value_in: Option<String>,
    /// The income statement's Commodities choice, as the Reports P&L reads it
    /// (`value`, `atCost`, `only`, `except` beside `valueIn`). A client sends
    /// only what differs from as recorded.
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    at_cost: bool,
    #[serde(default)]
    only: Option<Vec<String>>,
    #[serde(default)]
    except: Option<Vec<String>>,
    /// Ask for the Accounts reading. Absent, `accounts` answers `null`: a
    /// reading only one tab shows is computed only while that tab is open.
    #[serde(default)]
    accounts: Option<AccountsIn>,
    /// Ask for the generated transactions. Off by default for the same reason.
    #[serde(default)]
    journal: bool,
    // A client sends it only when true, so an older engine
    // (`deny_unknown_fields`) still answers an unticked page.
    /// Compare vs actuals: also run the scenario as projected on the
    /// first actual day and answer `compare`. Needs `lookback >= 1`.
    #[serde(default)]
    compare: bool,
}

impl RunRequest {
    /// The income statement's [`Conversion`], with the `value` spelling its
    /// statement echoes: the Reports P&L's own parse, so the two refuse the
    /// same things.
    fn conversion(&self) -> Result<(Conversion, &'static str), AppError> {
        // Each list as the query string spells it. `[""]` is the
        // bare-number commodity, which that spelling writes as `only=`; an
        // empty list names nothing, so it filters nothing.
        let comma_list = |symbols: &Option<Vec<String>>| {
            symbols
                .as_ref()
                .filter(|symbols| !symbols.is_empty())
                .map(|symbols| symbols.join(","))
        };
        let (only, except) = (comma_list(&self.only), comma_list(&self.except));
        parse_conversion(ConversionQuery {
            value: self.value.as_deref(),
            value_in: self.value_in.as_deref(),
            at_cost: self.at_cost.then_some("1"),
            only: only.as_deref(),
            except: except.as_deref(),
        })
    }
}

/// `accounts` in a run request: which reading of the columns, and whether
/// accounts with nothing in any column are rows too.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AccountsIn {
    /// Before 2026-10-28 the tab had a Change/Balance switch; each section now
    /// reads its own way. Still accepted from an older page, and ignored.
    #[serde(default)]
    #[allow(dead_code)]
    mode: Option<String>,
    #[serde(default)]
    empty: bool,
}

/// `lookback`, defaulted and bounded: the statements carry `lookback + count`
/// columns, so together they are held to the same [`MAX_BUCKETS`] every
/// other report's columns are.
fn checked_lookback(lookback: Option<usize>, count: usize) -> Result<usize, AppError> {
    let lookback = lookback.unwrap_or(DEFAULT_LOOKBACK);
    match lookback.checked_add(count) {
        Some(columns) if columns <= MAX_BUCKETS => Ok(lookback),
        _ => Err(AppError::BadRequest(format!(
            "lookback {lookback} plus count {count} is more than {MAX_BUCKETS} columns"
        ))),
    }
}

/// A comparison needs an actual period to compare, and its
/// statements carry `2 × lookback` columns, held to [`MAX_BUCKETS`].
fn checked_compare(compare: bool, lookback: usize) -> Result<(), AppError> {
    if !compare {
        return Ok(());
    }
    if lookback == 0 {
        return Err(AppError::BadRequest(
            "compare needs at least one actual period (lookback is 0)".to_string(),
        ));
    }
    match lookback.checked_mul(2) {
        Some(columns) if columns <= MAX_BUCKETS => Ok(()),
        _ => Err(AppError::BadRequest(format!(
            "compare with lookback {lookback} is {} columns, more than {MAX_BUCKETS}",
            lookback.saturating_mul(2)
        ))),
    }
}

/// `?end=&count=&depth=` — the seed window.
///
/// Deliberately NO `interval`: the seeded lines are MONTHLY and their figures
/// are monthly averages, so an interval param could only offer a window whose
/// buckets do not match the lines it produces. The three that remain are
/// resolved through the same [`Window`] every other report uses, so an
/// out-of-range `count` is refused here exactly as it is there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SeedQuery {
    end: Option<String>,
    count: Option<usize>,
    depth: Option<usize>,
}

// ===========================================================================
// Decoding a request body into the engine's model
// ===========================================================================

/// A blank commodity is the bare-number commodity `""`, which books written in
/// bare numbers (`2,500.00`) are in: their scenarios are too, and a scenario
/// file is its own hledger file, so no `D` directive in the journal re-reads
/// its bare numbers as anything else. Refusing it left those books unable to
/// save a projection at all.
fn amount_from_wire(amount: &AmountIn) -> Result<Amount, AppError> {
    let commodity = amount.commodity.trim();
    let quantity = dec_from_wire(&amount.quantity)?;
    let precision = amount.precision.unwrap_or(quantity.places);
    // The same bound `dec_from_wire` puts on `places` (SEC-5), for the same
    // reason: the engine rounds to this at every step and the writer pads to it,
    // so it is a scale the client chooses, and no journal amount re-reads wider.
    if precision > MAX_PARSE_PLACES {
        return Err(AppError::BadRequest(format!(
            "amount precision {precision} is out of range (expected 0..={MAX_PARSE_PLACES})"
        )));
    }
    Ok(Amount {
        commodity_as_written: None,
        commodity: Commodity(commodity.to_string()),
        quantity,
        // A style with only `precision` load-bearing. The engine reads nothing
        // else from it (the file WRITER will, and takes the
        // journal's own style then) — see `WireAmount::precision`.
        style: AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision,
        },
        cost: None,
        lot: None,
    })
}

/// [`amount_from_wire`] plus the lot and cost its `annotation` states, read
/// under `styles` as the file will read them. It is laid out as `styles`
/// declare its commodity, or with their `decimal-mark`: a number typed into a
/// `decimal-mark ,` file has to be written `$100,00` there.
fn annotated_from_wire(amount: &AmountIn, styles: &JournalStyles<'_>) -> Result<Amount, AppError> {
    let mut decoded = amount_from_wire(amount)?;
    if let Some(declared) = styles.declared_style(&decoded.commodity) {
        decoded.style.side = declared.side;
        decoded.style.spaced = declared.spaced;
    }
    decoded.style.decimal_mark = Some(styles.decimal_mark_for(&decoded.commodity));
    match amount.annotation.as_deref() {
        None => Ok(decoded),
        Some(annotation) => {
            let written_on = amount
                .annotated_quantity
                .as_ref()
                .map(dec_from_wire)
                .transpose()?;
            annotated_on(&decoded, annotation, written_on, styles).map_err(refused)
        }
    }
}

/// An opening balance: an amount, never a cost or a lot.
fn opening_from_wire(amount: &AmountIn) -> Result<Amount, AppError> {
    if amount.annotation.is_some() {
        return Err(AppError::BadRequest(
            "an opening balance is a balance, so it carries no cost or lot".to_string(),
        ));
    }
    amount_from_wire(amount)
}

fn account_from_wire(account: &str) -> Result<AccountName, AppError> {
    let trimmed = account.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "a scenario line needs an account".to_string(),
        ));
    }
    Ok(AccountName(trimmed.to_string()))
}

/// An optional account: absent, `null` and blank all mean "none".
fn optional_account(account: Option<&String>) -> Result<Option<AccountName>, AppError> {
    match account.map(|account| account.trim()) {
        None | Some("") => Ok(None),
        Some(account) => account_from_wire(account).map(Some),
    }
}

fn growth_from_wire(growth: &GrowthIn) -> Result<Growth, AppError> {
    let unit = GrowthUnit::parse(&growth.unit).ok_or_else(|| {
        AppError::BadRequest(format!(
            "unknown growth unit '{}' (expected week, month or year)",
            growth.unit
        ))
    })?;
    Ok(Growth {
        rate: dec_from_wire(&growth.rate)?,
        unit,
    })
}

fn role_from_wire(role: Option<&str>) -> Result<LineRole, AppError> {
    match role.map(str::trim) {
        None | Some("") => Ok(LineRole::Flow),
        Some(other) => LineRole::parse(other).ok_or_else(|| {
            AppError::BadRequest(format!(
                "unknown line role '{other}' (expected flow or asset)"
            ))
        }),
    }
}

fn source_from_wire(source: Option<&str>) -> Result<LineSource, AppError> {
    match source.map(str::trim) {
        None | Some("") | Some("journal") => Ok(LineSource::Journal),
        Some("unbudgeted") => Ok(LineSource::Unbudgeted),
        Some(other) => Err(AppError::BadRequest(format!(
            "unknown line source '{other}' (expected journal or unbudgeted)"
        ))),
    }
}

/// A decoded scenario body whose edited lines still await their sign.
///
/// The sign of an `entry` depends on the journal's declared account types,
/// which are read inside a `compute` slot, while decoding (and bounding) a body
/// happens before one is claimed. So decoding keeps the magnitudes aside and
/// [`DecodedScenario::signed`] applies them once the types are at hand.
struct DecodedScenario {
    scenario: Scenario,
    /// One per line, in order: the typed magnitude, or `None` for a line whose
    /// `amount.quantity` is already signed.
    entries: Vec<Option<Dec>>,
    /// The `=` rules, in order. `scenario`'s own `auto_rules` stay empty
    /// until [`Self::signed`] renders the forms.
    rules: Vec<DecodedAuto>,
    /// The formats its texts are read and written under: its own, over what
    /// the main journal lends it ([`Declarations::styles`]).
    formats: ReadUnder,
}

/// One `=` rule after decoding, with the block it came from and its key.
struct DecodedAuto {
    rule: DecodedRule,
    block: Option<usize>,
    key: String,
}

/// A rule after decoding: read from its text, or a form whose rendering waits
/// for the account types its signs are inferred from.
enum DecodedRule {
    Raw(AutoPostingRule),
    Form(AutoRuleForm),
}

impl DecodedScenario {
    /// The scenario, each `entry` signed by its account's type: the main
    /// journal's `declared`, with the scenario's own winning — the types its
    /// [`WireScenario`] was read under.
    fn signed(self, declared: &BTreeMap<String, AccountType>) -> Result<Scenario, AppError> {
        let Self {
            mut scenario,
            entries,
            rules,
            formats,
        } = self;
        let styles = &JournalStyles::under(&formats);
        let declared = scenario_account_types(declared, &scenario.declares.types());
        // Each edited rule rendered under the same types the outbound `form`
        // was read with, then validated exactly as a rule sent as text is.
        let types = AccountTypes::from_declared(declared.clone());
        scenario.auto_rules = rules
            .into_iter()
            .map(|DecodedAuto { rule, block, key }| {
                let rule = match rule {
                    DecodedRule::Raw(rule) => rule,
                    DecodedRule::Form(form) => {
                        let text = render_rule(&form, &types, styles).map_err(|error| {
                            AppError::BadRequest(format!("an auto rule cannot be written: {error}"))
                        })?;
                        let rule = rule_from_text(&text, styles)?;
                        // Only an edited rule: one sent back as its text is
                        // the file's own, which other edits must not trip on.
                        if unbalanced_group(&rule).is_some() {
                            return Err(AppError::BadRequest(
                                "an auto rule's postings do not balance, and hledger --auto \
                                 refuses the file as soon as such a rule fires: choose the \
                                 account it is balanced against"
                                    .to_string(),
                            ));
                        }
                        rule
                    }
                };
                Ok(ScenarioAutoRule { block, key, rule })
            })
            .collect::<Result<_, AppError>>()?;
        for (line, entry) in scenario.lines.iter_mut().zip(entries) {
            if let Some(entry) = entry {
                line.amount.quantity =
                    signed_entry(&line.account.0, entry, &declared).map_err(|error| {
                        AppError::BadRequest(format!(
                            "line '{}' has an amount out of range: {error}",
                            line.id
                        ))
                    })?;
            }
        }
        Ok(scenario)
    }
}

/// Validate a scenario body and turn it into the engine's model.
///
/// The counts are checked FIRST, before a single line is decoded: the point of
/// the limits is to refuse an oversized scenario cheaply, and decoding ten
/// thousand lines in order to discover there are ten thousand of them is not
/// that.
///
/// `inherited` is what the main journal lends a scenario, its declared
/// commodity styles. A rule sent as text is read under them and the scenario's
/// own declarations, exactly as [`open_file`] read it.
fn scenario_from_wire(
    scenario: &ScenarioIn,
    inherited: &[(Commodity, AmountStyle)],
) -> Result<DecodedScenario, AppError> {
    if scenario.lines.len() > MAX_LINES {
        return Err(AppError::BadRequest(format!(
            "a scenario may have at most {MAX_LINES} lines (received {})",
            scenario.lines.len()
        )));
    }
    if scenario.events.len() > MAX_EVENTS {
        return Err(AppError::BadRequest(format!(
            "a scenario may have at most {MAX_EVENTS} events (received {})",
            scenario.events.len()
        )));
    }
    for (what, count, limit) in [
        ("comments", scenario.comments.len(), MAX_COMMENTS),
        ("pieces of file text", scenario.fixed.len(), MAX_FIXED),
        ("layout items", scenario.layout.len(), MAX_LAYOUT_ITEMS),
    ] {
        if count > limit {
            return Err(AppError::BadRequest(format!(
                "a scenario may have at most {limit} {what} (received {count})"
            )));
        }
    }

    let types = account_types_from_wire(&scenario.account_types)?;
    let declares = Declarations::from_text(&scenario.declarations)
        .and_then(|own| own.with_types(&types))
        .map_err(refused)?;
    let formats = declares.styles(inherited);
    let styles = &JournalStyles::under(&formats);

    let lines = scenario
        .lines
        .iter()
        .map(|line| {
            let role = role_from_wire(line.role.as_deref())?;
            if role == LineRole::Flow && line.opening.is_some() {
                return Err(AppError::BadRequest(format!(
                    "line '{}' states an opening balance, which only an asset row has: a flow \
                     line has no balance to open",
                    line.id
                )));
            }
            let gains = optional_account(line.gains.as_ref())?;
            if role == LineRole::Flow && gains.is_some() {
                return Err(AppError::BadRequest(format!(
                    "line '{}' names a gains account, which only an asset row has",
                    line.id
                )));
            }
            check_comment(&line.comment, || format!("line '{}' comment", line.id))?;
            check_comment(&line.rule_comment, || {
                format!("line '{}' rule comment", line.id)
            })?;
            Ok(ScenarioLine {
                comment: line.comment.clone(),
                rule_comment: line.rule_comment.clone(),
                counter: optional_account(line.counter.as_ref())?,
                gains,
                id: line.id.clone(),
                group: line.group.clone(),
                role,
                account: account_from_wire(&line.account)?,
                amount: annotated_from_wire(&line.amount, styles)?,
                // `simple`/`base`/`from`/`to` are echoes; `raw` is the fact.
                period: parse_period_spec(&line.period.raw),
                growth: line.growth.as_ref().map(growth_from_wire).transpose()?,
                opening: line.opening.as_ref().map(opening_from_wire).transpose()?,
                note: line.note.clone(),
                source: source_from_wire(line.source.as_deref())?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    let events = scenario
        .events
        .iter()
        .map(|event| {
            if event.postings.len() > MAX_EVENT_POSTINGS {
                return Err(AppError::BadRequest(format!(
                    "an event may have at most {MAX_EVENT_POSTINGS} postings (event '{}' \
                     has {})",
                    event.id,
                    event.postings.len()
                )));
            }
            let postings: Vec<Posting> = event
                .postings
                .iter()
                .map(|posting| {
                    Ok(virtual_posting(
                        account_from_wire(&posting.account)?,
                        annotated_from_wire(&posting.amount, styles)?,
                    ))
                })
                .collect::<Result<_, AppError>>()?;
            check_comment(&event.comment, || format!("event '{}' comment", event.id))?;
            for posting in &event.postings {
                check_comment(&posting.comment, || {
                    format!("event '{}' posting comment", event.id)
                })?;
            }
            // Index for index with `postings`, trailing empty ones dropped,
            // as a read gives them.
            let mut posting_comments: Vec<String> = event
                .postings
                .iter()
                .map(|posting| posting.comment.clone())
                .collect();
            while posting_comments.last().is_some_and(String::is_empty) {
                posting_comments.pop();
            }
            Ok(ScenarioEvent {
                comment: event.comment.clone(),
                posting_comments,
                id: event.id.clone(),
                // The one field here that reaches bucket math, so it gets the
                // same validation a `?end=` param does (RPT-4).
                date: checked_date("event date", &event.date)?,
                description: event.description.clone(),
                postings,
                counter: optional_account(event.counter.as_ref())?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    let entries = scenario
        .lines
        .iter()
        .map(|line| {
            line.entry
                .as_ref()
                .map(dec_from_wire)
                .transpose()
                .map_err(AppError::from)
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    let rules = auto_rules_from_wire(&scenario.auto_rules, styles)?;

    Ok(DecodedScenario {
        rules,
        formats,
        scenario: Scenario {
            declares,
            comments: scenario
                .comments
                .iter()
                .map(comment_from_wire)
                .collect::<Result<_, AppError>>()?,
            fixed: scenario
                .fixed
                .iter()
                .map(|fixed| FixedPiece {
                    key: fixed.key.clone(),
                    // The file's bytes are filled in at save, from the file.
                    raw: String::new(),
                })
                .collect(),
            layout: scenario
                .layout
                .iter()
                .map(layout_item_from_wire)
                .collect::<Result<_, AppError>>()?,
            auto_rules: Vec::new(),
            name: scenario.name.clone(),
            created: scenario.created.clone(),
            updated: scenario.updated.clone(),
            lines,
            events,
            cash: optional_account(scenario.cash.as_ref())?,
            // Never the client's: an update carries it from the
            // file on disk, and a create never has it.
            is_default: false,
        },
        entries,
    })
}

/// The scenario's own account types, each spelled as an `account` directive's
/// `type:` tag may spell it.
fn account_types_from_wire(
    types: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, AccountType>, AppError> {
    types
        .iter()
        .map(|(account, spelling)| {
            parse_account_type_tag(spelling)
                .map(|ty| (account.clone(), ty))
                .ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "account '{account}' has an unknown account type '{spelling}'"
                    ))
                })
        })
        .collect()
}

/// Each rule, decoded: its text read back as exactly one `=` block, or its
/// form checked for shape (the render waits for the account types), with
/// the block each came from.
fn auto_rules_from_wire(
    rules: &[AutoRuleIn],
    styles: &JournalStyles<'_>,
) -> Result<Vec<DecodedAuto>, AppError> {
    if rules.len() > MAX_AUTO_RULES {
        return Err(AppError::BadRequest(format!(
            "a scenario may have at most {MAX_AUTO_RULES} auto rules (received {})",
            rules.len()
        )));
    }
    rules
        .iter()
        .map(|rule| {
            let decoded = match (&rule.raw, &rule.form) {
                (Some(raw), None) => DecodedRule::Raw(rule_from_text(raw, styles)?),
                // A scenario's rules apply to forecasts and nothing else,
                // so each is written to say so to hledger too.
                (None, Some(form)) => DecodedRule::Form(AutoRuleForm {
                    forecast_only: true,
                    ..form_from_wire(form)?
                }),
                _ => {
                    return Err(AppError::BadRequest(
                        "an auto rule must carry exactly one of `raw` and `form`".to_string(),
                    ));
                }
            };
            Ok(DecodedAuto {
                rule: decoded,
                block: rule.block,
                key: rule.key.clone().unwrap_or_default(),
            })
        })
        .collect()
}

/// Refuse a comment no file could hold: longer than [`MAX_COMMENT_BYTES`], or
/// carrying a control character other than a line break or a tab. `what`
/// names it in the sentence.
fn check_comment(text: &str, what: impl FnOnce() -> String) -> Result<(), AppError> {
    if text.len() > MAX_COMMENT_BYTES {
        return Err(AppError::BadRequest(format!(
            "{} is {} bytes; a comment may be at most {MAX_COMMENT_BYTES}",
            what(),
            text.len()
        )));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(AppError::BadRequest(format!(
            "{} may not contain a control character",
            what()
        )));
    }
    Ok(())
}

/// A writer refusal about a field of the body, as the `400` it is.
fn refused(error: SerializeError) -> AppError {
    match error {
        SerializeError::Invalid(message) => AppError::BadRequest(message),
        other => AppError::Internal(other.to_string()),
    }
}

/// One comment piece: its text handed back (`raw`), or edited (`text`) and
/// written here in its style.
fn comment_from_wire(comment: &CommentIn) -> Result<ScenarioComment, AppError> {
    let key = &comment.key;
    for text in [&comment.raw, &comment.text, &comment.previous]
        .into_iter()
        .flatten()
    {
        check_comment(text, || format!("comment '{key}'"))?;
    }
    let style = comment
        .style
        .as_deref()
        .map(|style| {
            CommentStyle::parse(style).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "comment '{key}' has an unknown style '{style}' (expected note, section or \
                     block)"
                ))
            })
        })
        .transpose()?;
    let (style, raw) = match (&comment.raw, &comment.text, &comment.previous) {
        // Unchanged: `raw` alone, or the outbound comment handed straight
        // back, whose `text` is exactly what `raw` displays as.
        (Some(raw), text, None)
            if text.as_ref().is_none_or(|text| {
                comment_style(raw).is_some_and(|style| comment_text(style, raw) == *text)
            }) =>
        {
            let reads_as = comment_style(raw).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "comment '{key}' does not read as one comment: its raw text must be a run of \
                     comment lines or one `comment` block"
                ))
            })?;
            if style.is_some_and(|style| style != reads_as) {
                return Err(AppError::BadRequest(format!(
                    "comment '{key}' reads as a {}, not the {} it says it is",
                    reads_as.as_str(),
                    style.map_or("", CommentStyle::as_str)
                )));
            }
            (reads_as, raw.clone())
        }
        (None, Some(text), previous) => {
            let style = style.ok_or_else(|| {
                AppError::BadRequest(format!(
                    "comment '{key}' is edited text, which needs its `style`"
                ))
            })?;
            (
                style,
                comment_raw(style, text, previous.as_deref()).map_err(refused)?,
            )
        }
        _ => {
            return Err(AppError::BadRequest(format!(
                "comment '{key}' must carry its unchanged `raw` or its edited `text`, not both \
                 (and `previous` only with `text`)"
            )));
        }
    };
    Ok(ScenarioComment {
        key: key.clone(),
        style,
        raw,
    })
}

/// One layout item. An edited attached comment (`attachedText`) is written
/// `; ` + line here.
fn layout_item_from_wire(item: &LayoutItemIn) -> Result<LayoutItem, AppError> {
    let kind = ItemKind::parse(&item.kind).ok_or_else(|| {
        AppError::BadRequest(format!(
            "layout item '{}' has an unknown kind '{}' (expected rule, event, auto, comment or \
             fixed)",
            item.key, item.kind
        ))
    })?;
    let attached = match (&item.attached, &item.attached_text) {
        (None, None) => String::new(),
        (Some(raw), None) => {
            check_comment(raw, || format!("the comment attached to '{}'", item.key))?;
            raw.clone()
        }
        (None, Some(text)) => {
            check_comment(text, || format!("the comment attached to '{}'", item.key))?;
            attached_raw(text).map_err(refused)?
        }
        (Some(_), Some(_)) => {
            return Err(AppError::BadRequest(format!(
                "layout item '{}' must carry at most one of `attached` and `attachedText`",
                item.key
            )));
        }
    };
    Ok(LayoutItem {
        kind,
        key: item.key.clone(),
        origin: item.origin,
        disabled: item.disabled,
        attached,
    })
}

/// The check of a body's layout, as a `400` with the writer's own
/// sentence: every key names an entry exactly once and every entry is named.
/// An empty layout passes; it is derived at save.
fn checked_layout(scenario: Scenario) -> Result<Scenario, AppError> {
    check_layout(&scenario).map_err(refused)?;
    Ok(scenario)
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `POST /api/projections/run` — project a scenario forward.
///
/// Body: `{scenario, asOf?, interval?, count?, lookback?, depth?, valueIn?,
/// accounts?, journal?, compare?}`.
/// The scenario travels in the body precisely so that UNSAVED edits project;
/// nothing here touches the filesystem.
///
/// - `asOf=YYYY-MM-DD` (default: today) — the caller's today. The projection
///   starts at the CUTOFF: the start of the period
///   containing the earlier of this and the day after the latest real
///   transaction. It comes back as `actualsEnd`.
/// - `interval`, `count`, `depth` — as `/api/reports/cashflow`, through the same
///   [`Window`]. `depth` rolls up the cash flow statement's account lines.
/// - `lookback` (default 2) — full actual periods the statements show before
///   the forecast; `lookback + count` is held to `MAX_BUCKETS`.
/// - `valueIn=$` — the commodity balances are valued into. The cash series
///   adds generated flows unvalued, and warns about a scenario in another
///   commodity; the balance sheet values every column as the Reports tab does.
/// - `value`, `atCost`, `only`, `except` (with `valueIn`) — the income
///   statement's Commodities choice, read exactly as the Reports P&L reads
///   it: as recorded by default, each posting valued at its own date when
///   shown in a commodity, and the same `400`s. Its actual columns are the
///   Reports P&L over the same periods.
/// - `compare: true` — also answer `compare`: the `lookback` actual
///   periods beside the scenario as projected on their first day (its own
///   cached real side), `2 × lookback` columns per statement. `400` at
///   lookback 0 or past [`MAX_BUCKETS`]. With it, `accounts` and `journal`
///   ride inside `compare` and the top-level ones are `null`.
pub(crate) async fn run(
    State(state): State<AppState>,
    payload: Result<Json<RunRequest>, JsonRejection>,
) -> Result<Json<WireProjection>, AppError> {
    let request = json_body(payload)?;
    // Parsed first, so a choice the Reports P&L would refuse is a 400 here too.
    let (conversion, value_label) = request.conversion()?;
    let snapshot = state.snapshot();
    let window = Window::resolve_named(
        "asOf",
        request.as_of,
        request.interval.as_deref(),
        request.count,
        request.depth,
    )?;
    let lookback = checked_lookback(request.lookback, window.count)?;
    checked_compare(request.compare, lookback)?;
    // The statements' own target, so `valueIn: ""` (bare numbers) values the
    // balance sheet and cash in it too.
    let value_in = conversion.target().cloned();
    // Decoded (and bounded) BEFORE a `compute` slot is claimed: a scenario we
    // are going to refuse must not first wait for a core.
    let decoded = scenario_from_wire(&request.scenario, &snapshot.journal.commodity_styles)?;

    compute(move || {
        let journal = &snapshot.journal;
        // The real side is the snapshot's: built on the first run
        // for this key, then reused by every edit until the journal, the
        // period `today` falls in, the interval, the lookback or `valueIn`
        // changes.
        let cache = &snapshot.projections;
        let journal_facts = cache.facts(journal)?;
        // The scenario's own `account` directives type the real accounts too,
        // and key a real side of their own.
        let facts = journal_facts.beside(journal, &decoded.scenario.declares.accounts);
        // Disabled entries are the engine's to leave out (`Scenario::active`),
        // and a body with no layout has none.
        let scenario = checked_layout(decoded.signed(&facts.shape().declared)?)?;
        let key = facts.key(&window.end, window.interval, lookback, value_in)?;
        let real = cache.side(journal, &facts, &key)?;
        // ONE expansion serves every reading: the cash series and runway are
        // read off it inside `project_cached`, and the statements below are
        // built over the same generated transactions and prices.
        let mut projection = project_cached(&scenario, &real, window.count, window.depth)?;
        // A rule posting to an account nothing knows is a typo
        // more often than not. hledger accepts it, so it is a warning — about
        // the rules that run, never a disabled one.
        projection.warnings.extend(auto_rule_account_warnings(
            &scenario.active(),
            facts.named_accounts(),
        ));
        let statements = projected_statements(
            &real,
            &facts,
            &projection.forecast,
            &StatementOpts {
                valuation: Valuation::Market,
                bs_depth: None,
                // The page's depth slider: `hledger is --depth N`.
                is_depth: Some(window.depth),
                cf_depth: window.depth,
                // The page shows `projected_income_statement` instead.
                income_statement: false,
            },
        )?;
        // The income statement the page shows: the Reports P&L's converted
        // path under the Commodities choice. `projected_statements` above
        // builds only the balance sheet and the cash flow statement.
        let income_statement = projected_income_statement(
            journal,
            &real,
            &facts,
            &projection.forecast,
            &conversion,
            Some(window.depth),
        )?;
        // The Accounts reading: every account per column over `lookback ++
        // buckets` (`hledger balance -M --forecast`, `-H` for balances,
        // `-E --declared` for empty accounts), as written: no valuation,
        // natural signs. With `empty`, the known accounts are
        // `known_accounts`: hledger's `-E --declared`, widened to every
        // account the journal ever posts to.
        // The balance sheet's outline labels.
        let names = &facts.shape().names;
        let statement_opts = StatementOpts {
            valuation: Valuation::Market,
            bs_depth: None,
            is_depth: Some(window.depth),
            cf_depth: window.depth,
            // The page shows `projected_income_statement` instead.
            income_statement: false,
        };
        // With `compare`, the Accounts and Journal
        // readings are the comparison's, so the forward ones are not built.
        let accounts_opts = request.accounts.as_ref().map(|accounts| AccountsOpts {
            depth: window.depth,
            empty: accounts.empty,
        });
        let accounts = accounts_opts
            .filter(|_| !request.compare)
            .map(|opts| {
                projected_accounts(&real, &facts, &projection.forecast, &opts)
                    .map(|report| WireAccountReport::from(&report))
            })
            .transpose()?;
        // Built only when the Journal reading is asked for.
        let declared = request.journal.then(|| snapshot.view.declared(journal));
        let journal_of = |projection: &Projection| {
            declared.as_ref().map(|declared| {
                forecast_journal(projection, &RowContext::new(journal, declared), declared)
            })
        };
        let generated = if request.compare {
            None
        } else {
            journal_of(&projection)
        };
        // Compare vs actuals: the projection made on the first actual day, from its own
        // cached real side, beside the forward run's actual columns.
        let compare = match key.backtest()?.filter(|_| request.compare) {
            None => None,
            Some(backtest_key) => {
                let backtest = cache.side(journal, &facts, &backtest_key)?;
                let as_projected = project_backtest(&scenario, &real, &backtest, window.depth)?;
                let compared = compared_statements(
                    &real,
                    &backtest,
                    &facts,
                    &as_projected.forecast,
                    &statement_opts,
                )?;
                let compared_income = compared_income_statement(
                    journal,
                    &real,
                    &backtest,
                    &facts,
                    &as_projected.forecast,
                    &conversion,
                    Some(window.depth),
                )?;
                let accounts = accounts_opts
                    .map(|opts| {
                        compared_accounts(&real, &backtest, &facts, &as_projected.forecast, &opts)
                            .map(|report| WireAccountReport::from(&report))
                    })
                    .transpose()?;
                let (balance_sheet, income_statement, cash_flow) = wire_statements(
                    &compared_as_projected(compared),
                    &compared_income,
                    value_label,
                    names,
                )?;
                Some(WireComparison {
                    from: backtest_key.cutoff.clone(),
                    actuals_end: projection.start.clone(),
                    columns: lookback,
                    cash: WireCompareCash {
                        opening: wire_mixed(&as_projected.cash.opening),
                        actual: projection.cash.history.iter().map(wire_mixed).collect(),
                        projected: as_projected.cash.values.iter().map(wire_mixed).collect(),
                    },
                    balance_sheet,
                    income_statement,
                    cash_flow,
                    accounts,
                    journal: journal_of(&as_projected),
                    warnings: backtest_warnings(&projection, &as_projected),
                })
            }
        };
        Ok(WireProjection {
            accounts,
            journal: generated,
            compare,
            ..WireProjection::new(
                &projection,
                wire_statements(&statements, &income_statement, value_label, names)?,
            )
        })
    })
    .await
}

/// `GET /api/projections/seed` — a starting scenario built from the journal.
///
/// The journal's `~` rules become authored lines; every revenue or expense
/// category those rules do not mention becomes one MONTHLY line at its average
/// over the window, flagged `source: "unbudgeted"` so the table can say it is an
/// estimate from history rather than something the user wrote.
///
/// - `end=YYYY-MM-DD` (default: today) — the last day of the averaging window.
/// - `count=N` (default: 12) — how many monthly buckets to average over.
/// - `depth=N` (default: 2) — how finely the unbudgeted categories are named.
///
/// The unbudgeted half is [`ledgeline_core::reports::budget_gaps`], unchanged —
/// the same function, over the same window, that `/api/budget/gaps` serves.
pub(crate) async fn seed(
    State(state): State<AppState>,
    Query(query): Query<SeedQuery>,
) -> Result<Json<WireScenario>, AppError> {
    let snapshot = state.snapshot();
    // `None` for the interval, so it resolves to monthly — which is the only
    // interval a monthly average can be read over.
    let window = Window::resolve(query.end, None, query.count, query.depth)?;
    debug_assert_eq!(window.interval, Interval::Monthly);

    compute(move || {
        let journal = &snapshot.journal;
        let declared: BTreeMap<String, _> = declared_types(&account_decls(journal));
        let scenario = seed_scenario(
            &journal.transactions,
            &journal.periodic_transactions,
            &SeedOpts {
                window: &BudgetOpts {
                    end: &window.end,
                    interval: window.interval,
                    count: window.count,
                    depth: window.depth,
                    budget_desc: None,
                },
                declared: &declared,
                styles: &journal.commodity_styles,
            },
        )?;
        // A seed is no file, so it declares nothing of its own.
        Ok(WireScenario::new(&scenario, journal, &declared, &[]))
    })
    .await
}

/// A decoded body made ready to write, as a save and a render both need it.
struct Writable {
    /// Signed, its rules' forms rendered, and every unbalanced group from
    /// before counter-accounts were stored given the counter-account the engine already books it to.
    scenario: Scenario,
    /// The main journal's declared account types: what a save reads the file
    /// under (the file's own declarations are merged over them as it reads).
    declared: BTreeMap<String, AccountType>,
    /// `declared` with the scenario's own types winning: what the scenario
    /// was signed under, and what a render with no file to read classifies by.
    merged: BTreeMap<String, AccountType>,
}

/// `decoded`, as a save writes it: its magnitudes signed by the main
/// journal's declared types (the scenario's own winning) and its rules'
/// forms rendered ([`DecodedScenario::signed`]), then the counter-account upgrade —
/// a group from before counter-accounts that does not balance is written with the default
/// counter-account the engine already books it to, so the file becomes plain
/// balanced hledger and no number moves.
///
/// Blocking work (it walks the declared accounts and the history), so it is
/// called inside `compute`.
fn writable(decoded: DecodedScenario, journal: &Journal) -> Result<Writable, AppError> {
    let declared = declared_types(&account_decls(journal));
    let merged = scenario_account_types(&declared, &decoded.scenario.declares.types());
    let scenario = decoded.signed(&declared)?;
    let history = History {
        txns: &journal.transactions,
        prices: &journal.prices,
    };
    let cutoff = forecast_cutoff(
        &today_utc(),
        latest_real_date(history.txns),
        Interval::Monthly,
    )?;
    let defaults = CounterDefaults::new(
        &history,
        &AccountTypes::from_declared(merged.clone()),
        &cutoff,
        scenario.cash.as_ref(),
        None,
    )?;
    Ok(Writable {
        scenario: upgrade_legacy_counters(&scenario, &defaults),
        declared,
        merged,
    })
}

/// `POST /api/projections/render`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RenderRequest {
    /// The entry, and at most one layout item: its own. It may carry the rest
    /// of the scenario too, which is not rendered: a step change's `line:`
    /// value is decided over every line the body holds, as a save decides it
    /// over the whole scenario.
    scenario: ScenarioIn,
    /// The entry to render: a rule's `group`, a one-off's `id`, an `=` rule's
    /// or a comment's `key`.
    key: String,
}

/// The answer: the entry's text, `\n` line ends, no header.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRenderedEntry {
    text: String,
}

/// `POST /api/projections/render` — one entry's exact text, as a save would
/// write it new or edited: the editor's "Writes:" preview.
///
/// The body is decoded and signed exactly as a save's ([`writable`]: the main
/// journal's declared types and lent styles with the scenario's own
/// declarations over them, the counter upgrade), then
/// [`render_entry`] writes it through the writer's own body path and re-reads
/// it. A refusal is the writer's own sentence, as a `400`.
///
/// It reads and writes NO file: no discovery, no `import_writes` lock, nothing
/// on disk. Bounded as `run` is, plus at most one layout item.
pub(crate) async fn render(
    State(state): State<AppState>,
    payload: Result<Json<RenderRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if request.scenario.layout.len() > 1 {
        return Err(AppError::BadRequest(format!(
            "a render is of one entry, so its scenario may carry at most one layout item (received \
             {})",
            request.scenario.layout.len()
        )));
    }
    let snapshot = state.snapshot();
    let decoded = scenario_from_wire(&request.scenario, &snapshot.journal.commodity_styles)?;
    let key = request.key;
    let Json(body) = compute(move || {
        let Writable {
            scenario, merged, ..
        } = writable(decoded, &snapshot.journal)?;
        let text = render_entry(&scenario, &key, &merged, &snapshot.journal.commodity_styles)
            .map_err(|error| match error {
                SerializeError::Invalid(message) => AppError::BadRequest(message),
                other => AppError::Internal(format!("the entry did not render correctly: {other}")),
            })?;
        Ok(WireRenderedEntry { text })
    })
    .await?;
    Ok(no_store(body))
}

// ===========================================================================
// Scenario FILES
// ===========================================================================
//
// Three routes over the `*.journal` files in the open journal's own directory
// tree: list them, read one as a scenario, write one back.
//
// # Five things this write path does NOT do, and `budget_api` does
//
// They are the reason this is its own pipeline rather than a call into that
// one, and each is a consequence of the same fact: **a projection file is by
// definition not included from the main journal.**
//
//  1. **Resolution is discovery-set membership, not `Journal::source_files`.**
//     `budget_api::journal_path` resolves a handle by membership in the set of
//     files the journal was parsed from, and a projection file is not in it —
//     so that approach would `404` every single one. The set here is scanned in
//     THIS request and matched by exact string equality, exactly as `rules_api`
//     does and for the same reason its header gives.
//  2. **Validation is a STANDALONE parse.** `parse_journal_with_overrides`
//     against the main journal cannot see a file the main journal does not
//     include, so the overridden text would be parsed and then ignored. The
//     engine re-parses the written text on its own
//     (`serialize::write_scenario`) and requires the scenario to read back as
//     the numbers that were asked for.
//  3. **`state.reopen_editor()` is never called.** It re-opens the main
//     journal, which a non-included file cannot have changed. Calling it would
//     buy a full reparse and republish for nothing.
//  4. **No directory is ever created.** `Discovery::resolve_new` requires a
//     real, non-symlink parent that already exists; the Save As dialog offers
//     the directories the scan found, and making new ones is the user's job.
//  5. **A create is `O_EXCL`, not `atomic_write`.** The refusal to overwrite is
//     the KERNEL's, decided atomically at the open — `atomic_write`'s
//     temp-and-rename would happily replace an existing file, which is the
//     property that makes it right for an update and wrong for a create.
//     `revision: ""` means create, the same `NEW_FILE_REVISION` spelling the
//     rules editor and `hledger.conf` already use.
//
// # The no-write rule is enforced HERE
//
// "Saving is always Save As. The Projections tab never writes to
// `budget.journal` or to anything reachable by `include` from the main
// journal." The discovery scan cannot enforce that — it walks a directory tree
// and has no idea which files the journal includes — so the `PUT` checks the
// resolved path against `Journal::source_files` and refuses. A `GET` does not:
// the ask says to "default to using the active budget file", so reading one is
// the feature working.
//
// # Write serialization is `state.import_writes()`
//
// Deliberately not a new mutex. A projection file IS a journal file, and
// nothing stops a user from `include`-ing one from their main journal later;
// sharing the lock costs a little contention and removes a whole class of
// future bug.

/// The longest id accepted, in bytes — `PATH_MAX` on macOS. An id longer than
/// the platform's own path limit cannot name a file that exists, so this
/// refuses at no cost what the filesystem would refuse anyway, and it bounds
/// the string every error message below quotes.
const MAX_ID_BYTES: usize = 1024;

/// How many `/`-separated components an id may have.
///
/// **This is the scan's `MAX_PROJECTION_DEPTH + 1`**, and the `+ 1` is
/// load-bearing: the deepest file the scan can return has eight directory
/// components plus a file name, and a cap of eight would refuse an id the scan
/// itself had just handed out — the file would appear in the index and then
/// not open.
const MAX_ID_COMPONENTS: usize = 9;

/// The `revision` that means **"there is no file yet"**.
///
/// A `PUT` carrying it is a create; anything else is an edit against bytes that
/// exist. It can never collide with a real one — [`Fingerprint`] tokens are
/// always `LEN-HASH` in hex — and it is the spelling `rules_api` and
/// `import_api` already use, so the SPA has one convention rather than three.
const NEW_FILE_REVISION: &str = "";

/// The largest scenario file this module will read into memory.
///
/// Deliberately larger than the rules editor's cap, because a journal is a
/// journal: a user may point the tab at a file with a year of transactions in
/// it and only a handful of `~` rules. 8 MiB is a very large hand-maintained
/// journal and still a bounded read.
const MAX_SCENARIO_BYTES: usize = 8 << 20;

// ---------------------------------------------------------------------------
// Wire
// ---------------------------------------------------------------------------

/// One `*.journal` file in the listing.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProjectionFile {
    /// The file's path relative to the journal directory — the only handle a
    /// client ever gets, and never an absolute path.
    id: String,
    /// The display fallback, from the filename.
    label: String,
    /// `; projection: <name>`, for a `projection-*.journal` that has one.
    name: Option<String>,
    created: Option<String>,
    updated: Option<String>,
    /// Whether this is a `projection-*.journal` — the group the picker shows
    /// first, under its own heading.
    is_projection: bool,
    size_bytes: u64,
    /// Whether a `PUT` to this id could succeed. `false` for a file the main
    /// journal includes: the Projections tab is forbidden from writing to
    /// a plan of record, and a picker that offered Save over one would be
    /// offering something that is about to be refused.
    writable: bool,
    /// `; default-scenario: true` in the header: the raw marker,
    /// always `false` for a file whose header the listing does not read.
    is_default: bool,
}

/// `GET /api/projections`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireProjectionIndex {
    /// The journal directory's own final component, for a heading. Never a
    /// path.
    root_label: String,
    /// Whether this server has an editor bound at all.
    editable: bool,
    /// A scan cap was hit and the list is a subset. Surfaced so a user is never
    /// silently shown one.
    truncated: bool,
    files: Vec<WireProjectionFile>,
    /// The directories the scan found a journal in, relative, `""` for the
    /// root — what the Save As dialog offers instead of a free-text path.
    directories: Vec<String>,
    warnings: Vec<String>,
}

impl WireProjectionIndex {
    /// The answer when no journal is open, so there is no scan root.
    fn without_journal(editable: bool) -> Self {
        Self {
            root_label: "journal".to_string(),
            editable,
            truncated: false,
            files: Vec::new(),
            directories: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// `GET`/`PUT /api/projections/{*id}` — one file, read as a scenario.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireScenarioFile {
    id: String,
    label: String,
    /// [`Fingerprint::token`] over the file's **raw bytes** — the value a save
    /// sends back as its `revision`, so it cannot land on top of an edit made
    /// elsewhere. Never a hash of rendered text, which would be blind to
    /// exactly the bytes this writer preserves but does not model.
    revision: String,
    /// Whether a `PUT` to this id could succeed. See
    /// [`WireProjectionFile::writable`].
    writable: bool,
    /// Whether the file's header marks it as the default —
    /// always `false` for a file that is not a `projection-*.journal`, as in
    /// the listing. Output only: a save never takes it from the client.
    is_default: bool,
    scenario: WireScenario,
}

/// `PUT /api/projections/{*id}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SaveScenarioRequest {
    /// The revision read with the file, or `""` to CREATE.
    revision: String,
    scenario: ScenarioIn,
}

/// `PUT /api/projections/default`.
///
/// `id` is REQUIRED, and `null` means "no default": `deserialize_with` turns
/// off serde's habit of reading a missing `Option` as `None`, so an empty
/// `{}` is a `400` rather than a request to clear the default.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SetDefaultRequest {
    #[serde(deserialize_with = "Option::deserialize")]
    id: Option<String>,
}

/// One file `PUT /api/projections/default` rewrote.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireChangedFile {
    id: String,
    /// The file's revision before the write: what a client holding it must
    /// match to move its own revision forward.
    before: String,
    /// The revision of what is now on disk.
    after: String,
    /// Whether the file is now marked.
    is_default: bool,
}

/// The answer to `PUT /api/projections/default`: every file it changed,
/// unmarked files first and the newly marked one last, as they were written.
/// Empty for a no-op.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireDefaultChange {
    changed: Vec<WireChangedFile>,
}

// ---------------------------------------------------------------------------
// Ids, and the sentence each refusal gets
// ---------------------------------------------------------------------------

/// Syntactic validation, before ANY filesystem call.
///
/// This is why the 400-versus-404 split is decided on SHAPE rather than on
/// existence: a route that answered differently for `../../etc/passwd.journal`
/// depending on what is on disk would be an existence oracle.
fn validate_id(id: &str) -> Result<(), AppError> {
    let components: Vec<&str> = id.split('/').collect();
    let well_formed = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('/')
        && !id.contains('\\')
        && !id.contains(':')
        && !ledgeline_core::text::has_ascii_control(id)
        && is_journal_name(id)
        && components.len() <= MAX_ID_COMPONENTS
        && components
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..");
    if well_formed {
        Ok(())
    } else {
        Err(malformed_id(id))
    }
}

/// The one `400` every syntactic rejection returns.
///
/// One sentence for all of them on purpose: the differences between them are
/// about the caller's own input, and spelling each out buys a client nothing
/// while giving anyone probing the route a finer-grained signal.
fn malformed_id(id: &str) -> AppError {
    AppError::BadRequest(format!(
        "{} is not a usable projection id: an id is the file's path relative to the journal \
         directory, forward-slash separated, at most {MAX_ID_COMPONENTS} plain components and \
         {MAX_ID_BYTES} bytes, and it must end in `.journal`",
        quoted(id)
    ))
}

/// The one `404` every resolution failure returns.
///
/// **Identical for every cause** — not scanned, not there, not a regular file,
/// a symlink, outside the root, skipped by a cap — so the route cannot be used
/// to tell any of those apart. It names the caller's own id and nothing else.
fn unresolved(id: &str) -> AppError {
    AppError::NotFound(format!(
        "no journal file {} is available beside this journal",
        quoted(id)
    ))
}

/// The one `409`, shared by all three staleness checks (the revision the client
/// sent, the re-read immediately before the write, and the inode identity).
///
/// All three mean the same thing to the user and call for the same action, and
/// distinguishing them would leak the timing of somebody else's write.
fn stale(id: &str) -> AppError {
    AppError::Conflict(format!(
        "{} changed on disk since you opened it, so nothing was written. Re-open it and re-apply \
         your changes.",
        quoted(id)
    ))
}

/// A `500` for an I/O failure while READING.
///
/// The [`std::io::Error`] is surfaced verbatim, which is safe for the reason
/// `rules_api::read_failed` records at length: an `io::Error` that std itself
/// produced carries no path, and every error on this path comes straight from
/// `File::open` or `read_to_end`.
fn read_failed(id: &str, error: &std::io::Error) -> AppError {
    AppError::unless_not_downloaded(
        error,
        AppError::Internal(format!("could not read {}: {error}", quoted(id))),
    )
}

/// A `500` for an I/O failure while WRITING — and deliberately only the
/// [`std::io::ErrorKind`], because `atomic_write` can fail with an error *we*
/// built that names the journal directory, which is precisely the disclosure
/// the error sentences here exist to prevent.
fn write_failed(id: &str, error: &std::io::Error) -> AppError {
    AppError::unless_not_downloaded(
        error,
        AppError::Internal(format!(
            "could not write {}: {}. Nothing was changed.",
            quoted(id),
            error.kind()
        )),
    )
}

/// How a [`CreateRefusal`] is reported.
///
/// `OutsideRoot` and `DirectoryMissing` collapse into the ordinary `404`: both
/// are about places this server declined to look, and a message that changed
/// when a path outside the root happened to exist is a filesystem oracle.
/// `Exists` is safe to report as itself — it is only reachable for a confined,
/// non-hidden `.journal` name below the root, which is the exact set
/// `GET /api/projections` already publishes — and the Save As dialog shows it
/// as "a file already exists there".
fn create_refused(id: &str, refusal: CreateRefusal) -> AppError {
    match refusal {
        // Of everything `Malformed` covers, a name Windows cannot hold is the
        // one a person types without knowing it is wrong, so it gets a reason.
        CreateRefusal::Malformed => ledgeline_core::vault::portability_error(id).map_or_else(
            || malformed_id(id),
            |error| AppError::BadRequest(format!("{error}. Choose another name.")),
        ),
        CreateRefusal::OutsideRoot | CreateRefusal::DirectoryMissing => unresolved(id),
        CreateRefusal::Exists => AppError::Conflict(format!(
            "a file already exists at {}. Choose another name, or open that file and save over it.",
            quoted(id)
        )),
    }
}

/// The no-write refusal: the file is part of the main journal, and the
/// Projections tab never writes to a plan of record. Shared by a save and by
/// `PUT /api/projections/default`, so the two cannot word it differently.
fn plan_of_record(id: &str) -> AppError {
    AppError::BadRequest(format!(
        "{} is part of your main journal, and a projection is never saved over a plan of record. \
         Save it under a new name instead.",
        quoted(id)
    ))
}

/// A [`SerializeError`] as an HTTP failure.
///
/// `Invalid` is the CALLER's — a name with a comma in it, an account that would
/// split at a double space — so it is a `400` carrying the engine's own
/// sentence, which already explains what hledger would have done with it. The
/// other two are OURS: the renderer produced something that did not read back,
/// which is a bug in this server and not something a caller can fix by sending
/// different bytes.
fn serialize_failed(id: &str, error: &SerializeError) -> AppError {
    match error {
        SerializeError::Invalid(message) => AppError::BadRequest(format!(
            "{} cannot be written as you asked: {message}",
            quoted(id)
        )),
        other => AppError::Internal(format!(
            "{} was NOT written, because the result did not read back correctly: {other}",
            quoted(id)
        )),
    }
}

/// A file on disk that does not read as a scenario, as a `400`.
///
/// Not [`serialize_failed`]: that one is about a WRITE, and on the read path it
/// answered a hand-edited file with a typo in it as a `500` saying the file
/// "was NOT written" — an engine fault, for a file nothing had tried to write.
/// The file is the user's and so is the fix, which is what a `400` says; the
/// engine's own sentence (a line number and what is wrong there, never a path)
/// tells them where to look.
fn unreadable_file(id: &str, error: &SerializeError) -> AppError {
    let detail = match error {
        SerializeError::Unreadable(message) | SerializeError::Invalid(message) => message.clone(),
        other @ SerializeError::NotRoundTripped(_) => other.to_string(),
    };
    AppError::BadRequest(format!(
        "{} cannot be opened as a projection: {detail}. Fix the file and open it again.",
        quoted(id)
    ))
}

// ---------------------------------------------------------------------------
// Reading a file
// ---------------------------------------------------------------------------

/// Read a discovered file's bytes, bounded and UTF-8 checked, and fingerprint
/// them.
///
/// The [`Fingerprint`] is over the **raw bytes**, before the UTF-8 decode,
/// which is the only hash a save may gate on: a hash of rendered text is blind
/// to trailing whitespace, CRLF and everything else this writer preserves but
/// does not represent, so it would let a save clobber someone else's edit and
/// report success.
fn read_file(path: &ProjectionPath, id: &str) -> Result<(String, Fingerprint), AppError> {
    // The cap bounds the READ itself rather than trimming afterwards, so an
    // enormous file is never held in memory even briefly: the vault reads at
    // most one byte past it and refuses the file. The open never follows a
    // symlink and insists on a regular file (`pinned.rs` under a `LocalVault`).
    let cap = u64::try_from(MAX_SCENARIO_BYTES).unwrap_or(u64::MAX);
    let raw = match path.vault().read_pinned(path.vault_path(), Some(cap)) {
        Ok((raw, _)) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            return Err(AppError::BadRequest(format!(
                "{} is larger than {MAX_SCENARIO_BYTES} bytes, so it is listed but cannot be \
                 opened as a projection",
                quoted(id)
            )));
        }
        Err(error) => return Err(read_failed(id, &path_free(error))),
    };
    let fingerprint = Fingerprint::of_bytes(&raw);
    let text = String::from_utf8(raw).map_err(|_| {
        AppError::BadRequest(format!(
            "{} is not valid UTF-8. Ledgeline reads and writes UTF-8 journals only; converting it \
             first (e.g. `iconv -f latin1 -t utf-8`) is what keeps a character from being silently \
             rewritten.",
            quoted(id)
        ))
    })?;
    Ok((text, fingerprint))
}

/// Whether a `PUT` to `path` is allowed — **the no-write guard**.
///
/// A file the main journal was parsed from is a plan of record, and the
/// Projections tab never writes to one. Compared against
/// `Journal::source_files`, which holds the vault's keys (canonical paths on the
/// desktop), as does [`ProjectionPath::as_path`] — both built by
/// [`ledgeline_core::vault::Vault::key`] — so this is an equality test between
/// two keys and not path arithmetic.
fn writable_path(sources: &[PathBuf], path: &FsPath) -> bool {
    !sources.iter().any(|source| source.as_path() == path)
}

/// One discovered file, as the listing renders it.
fn wire_file(found: &DiscoveredProjection, sources: &[PathBuf]) -> WireProjectionFile {
    WireProjectionFile {
        id: found.id.clone(),
        label: found.label.clone(),
        name: found.name.clone(),
        created: found.created.clone(),
        updated: found.updated.clone(),
        is_projection: found.is_projection,
        size_bytes: found.size_bytes,
        writable: writable_path(sources, found.path().as_path()),
        is_default: found.is_default,
    }
}

/// Read one discovered file as a scenario, with its revision.
fn open_file(
    found: &DiscoveredProjection,
    id: &str,
    writable: bool,
    declared: &BTreeMap<String, AccountType>,
    journal: &Journal,
) -> Result<WireScenarioFile, AppError> {
    let (text, fingerprint) = read_file(found.path(), id)?;
    let name = found.path().as_path().to_string_lossy().to_string();
    // The FALLBACK display name is the filename's label, so a file with no
    // `; projection:` marker still opens with a name — "a file without it still
    // loads, and takes its name from its filename".
    let scenario = WireScenario::read(&text, &name, &found.label, declared, journal)
        .map_err(|error| unreadable_file(id, &error))?;
    Ok(WireScenarioFile {
        id: id.to_string(),
        label: found.label.clone(),
        revision: fingerprint.token(),
        writable,
        // Gated as the listing is: only a projection file's
        // header is ever read as the default, so the two never disagree.
        is_default: found.is_projection && is_default_marked(&text),
        scenario,
    })
}

/// Where the journal lives — the vault the scan walks and the main file whose
/// directory is its root, and the only thing that makes a discovery set exist
/// at all. Taken from `snapshot`, so it is the storage of the journal served.
fn main_journal_file(snapshot: &Snapshot) -> Option<Arc<JournalLocation>> {
    snapshot.storage()
}

/// A storage failure as an [`std::io::Error`] that carries no path: the
/// underlying OS error when there is one, else just its kind. The vault's own
/// errors name a (relative) path, and [`read_failed`]/[`write_failed`] put
/// only the caller's id in a sentence.
fn path_free(error: VaultError) -> std::io::Error {
    match error {
        VaultError::Io { source, .. } => source,
        other => std::io::Error::from(other.kind()),
    }
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// The whole of a CREATE, synchronously, on the blocking pool.
fn create_scenario(
    discovery: &Discovery,
    id: &str,
    scenario: &Scenario,
    declared: &BTreeMap<String, AccountType>,
    journal: &Journal,
) -> Result<WireScenarioFile, AppError> {
    // `resolve_new`, since no scan can have found a file that is not there. It
    // is the only place in either crate that joins a caller's string onto the
    // root, and it does so under every guard its docs list.
    let path: ProjectionPath = discovery
        .resolve_new(id)
        .map_err(|refusal| create_refused(id, refusal))?;
    let name = path.as_path().to_string_lossy().to_string();
    // A new file is never the default, whatever it was saved
    // from, so Save As cannot make a second one.
    let scenario = if scenario.is_default {
        std::borrow::Cow::Owned(Scenario {
            is_default: false,
            ..scenario.clone()
        })
    } else {
        std::borrow::Cow::Borrowed(scenario)
    };
    let text = new_file_with_styles(&scenario, &name, declared, &journal.commodity_styles)
        .map_err(|error| serialize_failed(id, &error))?;

    // A brand-new file, refusing to touch one that is already there:
    // `Vault::create_new` is `O_CREAT | O_EXCL | O_NOFOLLOW` under a
    // `LocalVault`, so the refusal is the **kernel's**, decided atomically at
    // the moment of the open. That matters more than it looks:
    // [`Discovery::resolve_new`]'s own existence check expires the instant it
    // returns, so a create that leant on it would have a window in which
    // another process could put a file there and have it silently truncated.
    // Deliberately **not** `write_atomic`, whose temp-file-and-rename would
    // happily replace an existing file. Durable (`fsync`ed) before it returns.
    // The mode is the process umask's (`create_new_shared`), unlike a save,
    // which carries an existing file's mode forward: there is no previous mode
    // to carry, and a stricter one than the user's own editor would give them
    // is a surprise rather than a protection.
    path.vault()
        .create_new_shared(path.vault_path(), text.as_bytes())
        .map(|_| ())
        .map_err(path_free)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                // Lost the race with another writer between `resolve_new` and the
                // open. The kernel refused it; this is only how that is reported.
                create_refused(id, CreateRefusal::Exists)
            } else {
                write_failed(id, &error)
            }
        })?;

    let label = label_for(id);
    let written = WireScenario::read(&text, &name, &label, declared, journal)
        .map_err(|error| serialize_failed(id, &error))?;
    // The revision comes from what we WROTE, never from a re-read: a re-read
    // could pick up somebody else's write and hand this client a token for
    // bytes it has never seen, which is the precise way to make the next save
    // clobber that person silently.
    Ok(WireScenarioFile {
        id: id.to_string(),
        revision: Fingerprint::of_bytes(text.as_bytes()).token(),
        writable: true,
        is_default: false,
        scenario: written,
        label,
    })
}

/// `scenario` with each piece of file text it names holding the FILE's bytes
/// for it: a client sends file text by key alone. A key the file
/// does not hold keeps `""`, and the writer refuses it unless its origin
/// names file text, whose bytes are then the file's anyway.
fn with_file_text<'a>(
    doc: &ProjectionDoc,
    scenario: &'a Scenario,
) -> std::borrow::Cow<'a, Scenario> {
    if scenario.fixed.is_empty() {
        return std::borrow::Cow::Borrowed(scenario);
    }
    let fixed = scenario
        .fixed
        .iter()
        .map(|piece| FixedPiece {
            key: piece.key.clone(),
            raw: doc
                .fixed()
                .iter()
                .find(|file| file.key == piece.key)
                .map(|file| file.raw.clone())
                .unwrap_or_default(),
        })
        .collect();
    std::borrow::Cow::Owned(Scenario {
        fixed,
        ..scenario.clone()
    })
}

/// The whole of an UPDATE, synchronously, on the blocking pool.
///
/// Every `?` here is a decision not to write. The single pinned replace is the
/// last statement that can have an effect, and everything above it is either a
/// read or a pure computation.
fn update_scenario(
    sources: &[PathBuf],
    discovery: &Discovery,
    id: &str,
    revision: &str,
    scenario: &Scenario,
    declared: &BTreeMap<String, AccountType>,
    journal: &Journal,
) -> Result<WireScenarioFile, AppError> {
    // Security layer 2: a set scanned in THIS request, matched by exact string
    // equality. `root.join(id)` is unreachable from here.
    let found = discovery.resolve(id).ok_or_else(|| unresolved(id))?;
    let path = found.path().as_path();
    if !writable_path(sources, path) {
        // The no-write rule. A `GET` of this same id works, deliberately — reading the
        // active budget file is what the ask asked for.
        return Err(plan_of_record(id));
    }
    let name = path.to_string_lossy().to_string();

    let (text, fingerprint) = read_file(found.path(), id)?;
    // Checked BEFORE anything is rendered, so a client editing an older parse is
    // told the file moved rather than being handed a rendering failure that
    // describes the wrong problem and suggests the wrong fix.
    if fingerprint.token() != revision {
        return Err(stale(id));
    }

    let doc = ProjectionDoc::parse_with_styles(&text, &name, declared, &journal.commodity_styles)
        .map_err(|error| serialize_failed(id, &error))?;
    let mut scenario = with_file_text(&doc, scenario);
    // An amount sent without its `annotation` (a client from before the wire
    // carried one, or one that rebuilt the amount) takes its cost and lot back
    // from the file, so a save never drops a rule's `@`, `@@` or `{…}`. One
    // sent with an annotation keeps its own. A client therefore cannot REMOVE
    // a cost by leaving it out, which is fine while the editor cannot edit
    // costs; once it can, a removal has to be stated on the wire.
    if let Some(restored) = doc.with_written_amounts(&scenario) {
        scenario = std::borrow::Cow::Owned(restored);
    }
    // The default marker is the FILE's, not the client's: read
    // from the bytes the revision was just checked against, so a save keeps a
    // star set from anywhere — and one from an older client keeps it too.
    let marked = is_default_marked(&text);
    if scenario.is_default != marked {
        scenario.to_mut().is_default = marked;
    }
    // The engine's own second opinion: splice, re-parse the whole result as a
    // journal, and require the scenario to read back as the numbers asked for.
    let new_text =
        write_scenario(&doc, &scenario, &name).map_err(|error| serialize_failed(id, &error))?;

    if new_text == text {
        // A no-op writes NOTHING. Writing byte-identical content still bumps
        // mtime, and a user's own `entr` or `hledger import` watch loop would
        // see a spurious change — the lesson `rules_api` and `budget_api` both
        // record. The unchanged document is returned, so the client still gets
        // a fresh (identical) revision.
        //
        // Built from the `text` and `fingerprint` already in scope rather than
        // through `open_file`, which would re-open, re-read and re-parse this
        // file inside the write lock to reach the same two values. It is also
        // the more honest answer: the revision returned is the one that was
        // just checked against `revision`, over the very bytes this scenario
        // was rendered from.
        let unchanged = WireScenario::read(&text, &name, &found.label, declared, journal)
            .map_err(|error| serialize_failed(id, &error))?;
        return Ok(WireScenarioFile {
            id: id.to_string(),
            label: found.label.clone(),
            revision: fingerprint.token(),
            writable: true,
            is_default: found.is_projection && marked,
            scenario: unchanged,
        });
    }

    // Pinned to the scan's identity and to the revision the client edited.
    // The scan proved this name was a regular file inside the root; that proof
    // expired the moment the scan ended, and a name can become a symlink, a
    // FIFO or a different file entirely in between. `Vault::replace`
    // (`pinned::replace` under a `LocalVault`) re-checks both through the
    // descriptor it replaces, right up to the rename, and never follows a
    // link. A replace and not `create_new`: this file exists, and its mode is
    // carried forward (a projection carries account names and figures, so
    // `0600` staying `0600` is not hypothetical).
    let expected = Revision {
        fingerprint,
        identity: found.identity(),
    };
    found
        .path()
        .vault()
        .replace(found.path().vault_path(), new_text.as_bytes(), &expected)
        .map_err(|error| match error {
            VaultError::Changed { .. } => stale(id),
            other => write_failed(id, &path_free(other)),
        })?;

    // Deliberately NO `state.reopen_editor()`: it re-opens the main journal,
    // which a file the main journal does not include cannot have changed.
    let written = WireScenario::read(&new_text, &name, &found.label, declared, journal)
        .map_err(|error| serialize_failed(id, &error))?;
    Ok(WireScenarioFile {
        id: id.to_string(),
        label: found.label.clone(),
        revision: Fingerprint::of_bytes(new_text.as_bytes()).token(),
        writable: true,
        is_default: found.is_projection && marked,
        scenario: written,
    })
}

// ---------------------------------------------------------------------------
// The default scenario
// (its route, `set_default`, is at the end of the file)
// ---------------------------------------------------------------------------

/// The refusal for a file that is not one of Ledgeline's own scenario files:
/// the listing never reads another journal's header, and writing a
/// Ledgeline marker into a budget file is out of character.
fn not_a_scenario_file() -> AppError {
    AppError::BadRequest(
        "Only a scenario file Ledgeline saved (projection-….journal) can be the default. Use Save \
         as to make one."
            .to_string(),
    )
}

/// One file's pre-flighted edit: what is on disk now, and what replaces it.
struct MarkerEdit<'a> {
    found: &'a DiscoveredProjection,
    before: Fingerprint,
    text: String,
    on: bool,
}

/// Read `found` and compute its marker edit, writing nothing. `None` when the
/// file already reads as asked.
fn marker_edit(found: &DiscoveredProjection, on: bool) -> Result<Option<MarkerEdit<'_>>, AppError> {
    let (text, before) = read_file(found.path(), &found.id)?;
    Ok(set_default_marker(&text, on).map(|text| MarkerEdit {
        found,
        before,
        text,
        on,
    }))
}

/// Why a marker write failed, worded for how far the change had got.
///
/// Nothing written yet: the ordinary sentences, and "nothing was written" is
/// true. Something written: the sentence names every file that lost its mark,
/// because the user is now looking at a state they did not ask for.
fn marker_write_failed(
    written: &[WireChangedFile],
    edit: &MarkerEdit<'_>,
    error: VaultError,
) -> AppError {
    let id = &edit.found.id;
    let changed = matches!(error, VaultError::Changed { .. });
    if written.is_empty() {
        return if changed {
            AppError::Conflict(format!(
                "{} changed on disk while the default was being set. Nothing was written; try \
                 again.",
                quoted(id)
            ))
        } else {
            write_failed(id, &path_free(error))
        };
    }
    let reason = if changed {
        "it changed on disk".to_string()
    } else {
        path_free(error).kind().to_string()
    };
    let ids = written
        .iter()
        .map(|file| quoted(&file.id))
        .collect::<Vec<_>>()
        .join(", ");
    let message = if edit.on {
        format!(
            "Removed the default mark from {ids}, but could not mark {}: {reason}. No scenario is \
             the default now; try again.",
            quoted(id)
        )
    } else {
        format!(
            "Removed the default mark from {ids}, but could not remove it from {}: {reason}. Try \
             again.",
            quoted(id)
        )
    };
    if changed {
        AppError::Conflict(message)
    } else {
        AppError::Internal(message)
    }
}

/// The whole of `PUT /api/projections/default`, synchronously, under the write
/// lock: pre-flight everything, unmark the others, mark the
/// target last.
///
/// A failure part-way leaves too FEW markers rather than too many — "no
/// default" is today's behaviour, which is safe and visible, while two markers
/// could open the wrong file on the next launch with no error in sight.
fn set_default_in(
    sources: &[PathBuf],
    discovery: &Discovery,
    id: Option<&str>,
) -> Result<WireDefaultChange, AppError> {
    // 1. Pre-flight, with nothing written.
    let target = id
        .map(|id| {
            let found = discovery.resolve(id).ok_or_else(|| unresolved(id))?;
            if !found.is_projection {
                return Err(not_a_scenario_file());
            }
            if !writable_path(sources, found.path().as_path()) {
                return Err(plan_of_record(id));
            }
            Ok(found)
        })
        .transpose()?;
    // Every OTHER marked file, in id order. Only a projection file is ever
    // read as marked, and one the main journal includes is never written
    // — its marker stays, and the listing keeps saying so.
    let mut others: Vec<&DiscoveredProjection> = discovery
        .files
        .iter()
        .filter(|file| file.is_default && Some(file.id.as_str()) != id)
        .filter(|file| writable_path(sources, file.path().as_path()))
        .collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    let mut edits = Vec::with_capacity(others.len() + 1);
    for file in others {
        edits.extend(marker_edit(file, false)?);
    }
    if let Some(found) = target {
        edits.extend(marker_edit(found, true)?);
    }

    // 2 and 3. Each write pinned to its own pre-flight read, so a file that
    // moved since is refused (`Changed`) rather than overwritten.
    let mut changed: Vec<WireChangedFile> = Vec::with_capacity(edits.len());
    for edit in &edits {
        let expected = Revision {
            fingerprint: edit.before.clone(),
            identity: edit.found.identity(),
        };
        edit.found
            .path()
            .vault()
            .replace(
                edit.found.path().vault_path(),
                edit.text.as_bytes(),
                &expected,
            )
            .map_err(|error| marker_write_failed(&changed, edit, error))?;
        changed.push(WireChangedFile {
            id: edit.found.id.clone(),
            before: edit.before.token(),
            after: Fingerprint::of_bytes(edit.text.as_bytes()).token(),
            is_default: edit.on,
        });
    }
    Ok(WireDefaultChange { changed })
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/projections` — every `*.journal` file in the open journal's own
/// directory tree, `projection-*` first.
pub(crate) async fn index(State(state): State<AppState>) -> Result<Response, AppError> {
    let editable = state.editing_enabled();
    let snapshot = state.snapshot();
    let Some(main) = main_journal_file(&snapshot) else {
        return Ok(no_store(WireProjectionIndex::without_journal(editable)));
    };
    let sources = snapshot.journal.source_files.clone();
    // The recognition file is never a scenario source.
    let excluded = crate::accrual_api::excluded_from_projections(&state, &snapshot);
    // Through `compute`: a directory walk on a cold or network-mounted journal
    // directory is exactly the blocking work its semaphore and `spawn_blocking`
    // exist for, and running it on a tokio worker would stall the runtime the
    // desktop GUI is hosted in.
    let Json(body) = compute(move || {
        let discovery = discover_in(Arc::clone(main.vault()), main.main()).excluding(&excluded);
        Ok(WireProjectionIndex {
            root_label: discovery.root_label(),
            editable,
            truncated: discovery.truncated,
            files: discovery
                .files
                .iter()
                .map(|found| wire_file(found, &sources))
                .collect(),
            directories: discovery.directories(),
            // The default-conflict warning goes LAST, after the
            // scan's: the SPA reads it from there (`opening.ts`,
            // `defaultConflict`) rather than matching on its wording.
            warnings: discovery
                .warnings
                .iter()
                .cloned()
                .chain(default_conflict(&discovery))
                .collect(),
        })
    })
    .await?;
    Ok(no_store(body))
}

/// The vault path of the scenario file `id` names, resolved exactly as
/// [`document`] resolves it (shape first, then the scan, without the
/// recognition file). Blocking: it walks the journal's folder. For the
/// external editor, which opens the file rather than reading it.
pub(crate) fn scenario_path(
    state: &AppState,
    snapshot: &Snapshot,
    location: &JournalLocation,
    id: &str,
) -> Result<ledgeline_core::vault::VaultPath, AppError> {
    validate_id(id)?;
    let excluded = crate::accrual_api::excluded_from_projections(state, snapshot);
    Discovery::without_headers_in(Arc::clone(location.vault()), location.main())
        .excluding(&excluded)
        .resolve(id)
        .map(|found| found.path().vault_path().clone())
        .ok_or_else(|| unresolved(id))
}

/// `GET /api/projections/{*id}` — one journal file, read as a scenario.
pub(crate) async fn document(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    validate_id(&id)?;
    // No journal file means no scan root, so no id resolves. Answering the
    // ordinary `404` keeps this route from distinguishing "no journal open"
    // from "no such file".
    let snapshot = state.snapshot();
    let Some(main) = main_journal_file(&snapshot) else {
        return Err(unresolved(&id));
    };
    let sources = snapshot.journal.source_files.clone();
    // The recognition file is never a scenario source.
    let excluded = crate::accrual_api::excluded_from_projections(&state, &snapshot);
    let Json(body) = compute(move || {
        // The MAIN journal's account types, because a projection file usually
        // declares few of its own and the asset/flow discriminator needs them
        // (`serialize`'s header says why a name test will not do). The file's
        // own declarations are merged over them as it is read.
        //
        // Inside the closure, where `run` and `seed` already do it: walking
        // every declared account and cloning its name twice is blocking work,
        // and on a tokio worker it stalls the runtime the desktop GUI is
        // hosted in — the same reason the scan below is in here.
        let declared = declared_types(&account_decls(&snapshot.journal));
        // `without_headers`: this route resolves exactly one id and never looks
        // at a listing's display name, so opening the other 199 files to read
        // four comment lines out of each is work thrown away.
        let discovery = Discovery::without_headers_in(Arc::clone(main.vault()), main.main())
            .excluding(&excluded);
        let found = discovery.resolve(&id).ok_or_else(|| unresolved(&id))?;
        let writable = writable_path(&sources, found.path().as_path());
        open_file(found, &id, writable, &declared, &snapshot.journal)
    })
    .await?;
    Ok(no_store(body))
}

/// `PUT /api/projections/{*id}` — save a scenario. `revision: ""` creates.
///
/// The header comments are rewritten on every save: `created:` is carried
/// through from what the client loaded (or set to today for a new file), and
/// `updated:` is set to today. Neither is the client's to choose — a timestamp
/// a caller supplies is a timestamp that can say anything.
pub(crate) async fn save(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<SaveScenarioRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    validate_id(&id)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let snapshot = state.snapshot();
    let Some(main) = main_journal_file(&snapshot) else {
        return Err(unresolved(&id));
    };
    let sources = snapshot.journal.source_files.clone();
    // The recognition file is never a scenario source.
    let excluded = crate::accrual_api::excluded_from_projections(&state, &snapshot);
    // Decoded (and bounded) BEFORE the lock is taken and before a `compute`
    // slot is claimed: a scenario we are going to refuse must not first wait
    // for a core, and must not hold the write lock while it is refused.
    let mut decoded = scenario_from_wire(&request.scenario, &snapshot.journal.commodity_styles)?;
    let today = today_utc();
    decoded.scenario.created = Some(
        decoded
            .scenario
            .created
            .take()
            .unwrap_or_else(|| today.clone()),
    );
    decoded.scenario.updated = Some(today);
    let revision = request.revision;

    // `import_writes`, not a mutex of this route's own — see the section header.
    // A `tokio` mutex, because the guard is held across the blocking-pool
    // `.await` below.
    let _guard = state.import_writes().lock().await;
    let Json(body) = compute(move || {
        // The main journal's declared account types, inside the closure where
        // `run` and `seed` already do it: walking every declared account and
        // cloning its name twice is blocking work, and on a tokio worker it
        // stalls the runtime the desktop GUI is hosted in.
        //
        // It does now happen under `import_writes`, which the version above
        // this line did not. That is the right side to pay on: the lock
        // serializes writers to one journal directory, the runtime serializes
        // the whole application.
        let Writable {
            scenario, declared, ..
        } = writable(decoded, &snapshot.journal)?;
        let scenario = checked_layout(scenario)?;
        // Scanned in THIS request, never cached. That is the whole of security
        // layer 2: an id resolves against a set built from `read_dir` names
        // moments ago, so a cached set would be one that no longer describes
        // the disk, and a save would be authorized by a scan that happened
        // arbitrarily long ago.
        //
        // `without_headers` skips only the four comment lines at the top of
        // each *other* file in the tree, which this route never reads. The walk
        // and every guard on it are exactly as fresh — and this one ran up to
        // 200 pointless opens while holding that lock.
        let discovery = Discovery::without_headers_in(Arc::clone(main.vault()), main.main())
            .excluding(&excluded);
        if revision == NEW_FILE_REVISION {
            create_scenario(&discovery, &id, &scenario, &declared, &snapshot.journal)
        } else {
            update_scenario(
                &sources,
                &discovery,
                &id,
                &revision,
                &scenario,
                &declared,
                &snapshot.journal,
            )
        }
    })
    .await?;
    Ok(no_store(body))
}

/// `PUT /api/projections/default` — mark one scenario file as the one the
/// Projections tab opens, or (`{id: null}`) none.
///
/// The client sends no revision: every write is pinned to the server's
/// own read moments earlier, so an external edit is refused rather than
/// overwritten, and the answer's `before`/`after` let a client holding one of
/// these files move its revision forward without touching its unsaved edits.
pub(crate) async fn set_default(
    State(state): State<AppState>,
    payload: Result<Json<SetDefaultRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let SetDefaultRequest { id } = json_body(payload)?;
    if let Some(id) = &id {
        validate_id(id)?;
    }
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let snapshot = state.snapshot();
    let Some(main) = main_journal_file(&snapshot) else {
        // No journal, no files: nothing can be marked, and there is nothing
        // to clear.
        return match id {
            Some(id) => Err(unresolved(&id)),
            None => Ok(no_store(WireDefaultChange {
                changed: Vec::new(),
            })),
        };
    };
    let sources = snapshot.journal.source_files.clone();
    // The recognition file is never a scenario source.
    let excluded = crate::accrual_api::excluded_from_projections(&state, &snapshot);
    // `import_writes`, as a save: several files may be written, and a save of
    // one of them must not interleave.
    let _guard = state.import_writes().lock().await;
    let Json(body) = compute(move || {
        // WITH headers (`discover_in`), unlike a save: every marked file has
        // to be found, and that costs the same 4 KiB per projection file the
        // listing already reads.
        let discovery = discover_in(Arc::clone(main.vault()), main.main()).excluding(&excluded);
        set_default_in(&sources, &discovery, id.as_deref())
    })
    .await?;
    Ok(no_store(body))
}
