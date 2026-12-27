//! [`NativeEngine`]: Reporter's own report commands, computed
//! by core from the pre-flight's parse. No hledger, no process, no clock of
//! its own: iOS-safe, and the desktop's [`crate::HledgerEngine`] hands these
//! commands to it.
//!
//! | Command | Rows × columns | Built from |
//! | --- | --- | --- |
//! | `aging receivable\|payable` | party × Current, 1–30, … 91+ (`--buckets`), Total | core's open items ([`ledgeline_core::accrual::receivables`]) |
//! | `aging … --detail` | open item (sections: bucket) × Amount, Open balance; Number, Due, Days | same |
//! | `balances receivable\|payable` | party × Balance | same |
//! | `balances … --detail` | open item (sections: party) × Amount, Open balance, Balance | same |
//! | `statement cashflow` | lines in Operating, Investing, Financing, Cash × periods | `reports::cash_flow_statement` |
//! | `ledger [QUERY]` | posting (sections: account) × Amount, Balance | `assertions::posting_order` (hledger's register order) |
//! | `trial-balance` | account × Debit, Credit | `reports::account_types` (classified by declared type) |
//! | `insights` | metric × Previous, Current, Change | `reports::insights` |
//! | `saas` | metric × month | `reports::saas` |
//! | `subscriptions` | payee × Typical charge, Per year, Charges; Cadence, Last, Next | `reports::subscriptions` |
//! | `holdings` | security × Cost basis, Market value, Unrealized, Realized; Shares, Price | `holdings::compute_holdings` |
//! | `gains` | security × Unrealized, Realized, Total | same |
//! | `unbilled time` | customer × Hours; Oldest, Newest | `time::query::unbilled` |
//!
//! # Shared flags
//!
//! Every command reads the window (`-b -e -p --today`, see [`period`]).
//! The rest apply where they mean something, and are refused elsewhere with
//! the reason rather than ignored:
//!
//! - **Query terms** and `-C -U -P -R` (which become `status:`/`real:`
//!   terms) pick postings in `aging`, `balances`, `ledger` and
//!   `trial-balance`. In `aging`/`balances` they pick which open items
//!   show; matching always sees the whole book, so a payment is applied to
//!   its invoice whatever the filter.
//! - **`--pivot FIELD`** (hledger's fields: `code`, `desc`/`description`,
//!   `payee`, `note`, `status`, `acct`, or a tag, read from the posting,
//!   its transaction, then its account's declaration) groups `aging` and
//!   `balances` summaries in place of `--by`, and names `ledger` sections
//!   and `trial-balance` rows in place of the account.
//! - **An interval** (`-D -W -M -Q -Y`) makes columns in `statement
//!   cashflow` only.
//! - `--date2` is refused: core keeps secondary dates but no report reads
//!   them.
//!
//! "As of" commands (`aging`, `balances`, `holdings`, `subscriptions`,
//! `unbilled time`, and `trial-balance`'s balances) read the books at the
//! end of the window's last day ([`period::Window::as_of`]); with no end,
//! today.

mod open_items;
pub mod period;
mod statements;
mod summaries;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;

use ledgeline_core::commands::{Answer, CommandError};
use ledgeline_core::model::{Journal, Posting, Status, Transaction};
use ledgeline_core::parse::ParsedJournal;
use ledgeline_core::query::Query;
use ledgeline_core::reports::mixed_amount::MixedAmount;
use ledgeline_core::wire::{account_tag_map, inherited_account_tags};

use crate::engine::{Engine, EngineError, check_cells};
use crate::root::Inputs;
use crate::spec::{DataSpec, HledgerSpec, NativeCommand, NativeSpec};
use crate::table::{Cell, Column, DataTable, Mixed, Quantity, Row, Show, Styles, TableKind};

pub use period::Window;

/// Where a [`NativeEngine`] gets today's date.
#[derive(Debug, Clone)]
enum Clock {
    /// Asked each run (dates move at midnight).
    Live(fn() -> String),
    /// One date, for tests and `--today` on the CLI.
    Fixed(String),
}

/// Computes Reporter's own report commands, and hledger's
/// ([`Self::run_hledger`]). Stateless apart from its clock, with no cache:
/// each run is a few passes over the already parsed journals, which for
/// hledger's commands includes the reading steps hledger does (lots, costs,
/// auto postings, checks), so its time grows with the journal.
#[derive(Debug, Clone)]
pub struct NativeEngine {
    clock: Clock,
}

impl Default for NativeEngine {
    /// Today in UTC (core's iOS-safe clock). The desktop passes a local
    /// clock with [`NativeEngine::new`].
    fn default() -> Self {
        Self::new(ledgeline_core::assert_rules::today_utc)
    }
}

impl NativeEngine {
    /// An engine whose today is `clock()`, asked on every run.
    #[must_use]
    pub fn new(clock: fn() -> String) -> Self {
        Self {
            clock: Clock::Live(clock),
        }
    }

    /// An engine whose today is always `today` (`YYYY-MM-DD`).
    #[must_use]
    pub fn fixed(today: impl Into<String>) -> Self {
        Self {
            clock: Clock::Fixed(today.into()),
        }
    }

    fn today(&self) -> String {
        match &self.clock {
            Clock::Live(clock) => clock(),
            Clock::Fixed(today) => today.clone(),
        }
    }

    /// One Reporter command over `inputs`.
    ///
    /// # Errors
    /// [`EngineError::Command`] with the reason the command can't answer
    /// (a flag it doesn't take, no receivable account, a bad setting), or
    /// [`EngineError::TooManyCells`].
    pub fn run_native(&self, spec: &NativeSpec, inputs: &Inputs) -> Result<DataTable, EngineError> {
        let journal = merged(inputs.parsed())
            .ok_or_else(|| EngineError::Command("these books have no journal".into()))?;
        // hledger infers the cost of an entry balanced by two commodities on
        // every read, and values at cost through it.
        let journal = ledgeline_core::implied_costs::apply_cow(journal);
        let ctx = Ctx::new(spec, &journal, inputs.parsed(), &self.today())
            .map_err(EngineError::Command)?;
        let table = match &spec.command {
            NativeCommand::Aging {
                side,
                by,
                buckets,
                detail,
            } => {
                let matching = inputs
                    .aging_match()
                    .map_err(|e| EngineError::Command(e.into()))?;
                open_items::aging(&ctx, *side, *by, buckets, *detail, matching)
            }
            NativeCommand::Balances { side, by, detail } => {
                let matching = inputs
                    .aging_match()
                    .map_err(|e| EngineError::Command(e.into()))?;
                open_items::balances(&ctx, *side, *by, *detail, matching)
            }
            NativeCommand::StatementCashflow => statements::cashflow(&ctx),
            NativeCommand::Ledger => statements::ledger(&ctx),
            NativeCommand::TrialBalance => statements::trial_balance(&ctx),
            NativeCommand::Insights => summaries::insights(&ctx),
            NativeCommand::Saas => summaries::saas(&ctx),
            NativeCommand::Subscriptions => summaries::subscriptions(&ctx),
            NativeCommand::Holdings => summaries::holdings(&ctx),
            NativeCommand::Gains => summaries::gains(&ctx),
            NativeCommand::UnbilledTime => summaries::unbilled_time(&ctx),
        }
        .map_err(EngineError::Command)?;
        check_cells(table)
    }
}

impl Engine for NativeEngine {
    fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, EngineError> {
        match spec {
            DataSpec::Native(native) => self.run_native(native, inputs),
            DataSpec::Hledger(hledger) => self.run_hledger(hledger, inputs),
        }
    }
}

impl NativeEngine {
    /// An hledger report command, computed by core's
    /// [`ledgeline_core::commands`] over each journal as parsed on its own
    /// (hledger reads each `-f` file on its own).
    ///
    /// # Errors
    /// [`EngineError::NeedsHledger`] for a command, flag or query term core
    /// doesn't compute yet; [`EngineError::Command`] where hledger would
    /// refuse too (a failed balance assertion, a bad option);
    /// [`EngineError::TooManyCells`].
    pub fn run_hledger(
        &self,
        spec: &HledgerSpec,
        inputs: &Inputs,
    ) -> Result<DataTable, EngineError> {
        let needs = |reason: String| EngineError::NeedsHledger {
            command: spec.to_source_string(),
            reason,
        };
        let refusal = |error: CommandError| match error {
            CommandError::Unsupported(what) => needs(what),
            CommandError::Invalid(message) => EngineError::Command(message),
        };
        let options = spec
            .report_options(&self.today())
            .map_err(|error| refusal(error.into()))?;
        let files: Vec<&Journal> = inputs.parsed().iter().map(|p| &p.journal).collect();
        let table = match ledgeline_core::commands::run(&files, &options).map_err(refusal)? {
            Answer::Transactions(transactions) => DataTable::from_transactions(&transactions),
            Answer::Balance(report) => DataTable::from_balance(&report, Show::of_spec(spec)),
            Answer::PeriodicBalance(report) => {
                DataTable::from_periodic(&report, Show::of_spec(spec))
            }
            Answer::Register(lines) => DataTable::from_register(&lines, options.average),
            Answer::Aregister(lines) => DataTable::from_aregister(&lines),
            Answer::Budget(report) => DataTable::from_budget(&report, Show::of_spec(spec)),
            Answer::Compound(report) => DataTable::from_compound(&report, Show::of_spec(spec)),
        };
        let table = check_cells(table.with_pivot_header(spec))?;
        Ok(table.with_conversion(spec, inputs, &self.today()))
    }

    /// Whether [`Self::run_hledger`] computes `spec`'s command and options
    /// (the books can still need hledger: a CSV include). A caller with no
    /// hledger asks this before saying it needs one.
    #[must_use]
    pub fn computes(&self, spec: &HledgerSpec) -> bool {
        spec.report_options(&self.today())
            .is_ok_and(|options| ledgeline_core::commands::supports(&options).is_ok())
    }
}

/// A row of amounts, with nothing else set.
fn row(name: &str, label: &str, cells: Vec<Mixed>) -> Row {
    Row {
        name: name.to_string(),
        label: label.to_string(),
        depth: None,
        section: None,
        detail: None,
        fields: Vec::new(),
        cells: cells.into_iter().map(Cell::amount).collect(),
        total: None,
        average: None,
    }
}

/// Columns that are not periods, one per label.
fn named(labels: &[impl AsRef<str>]) -> Vec<Column> {
    labels
        .iter()
        .map(|label| Column {
            label: label.as_ref().to_string(),
            period: None,
        })
        .collect()
}

/// A table of `kind` with no rows yet.
fn table(
    ctx: &Ctx<'_>,
    kind: TableKind,
    header: &str,
    fields: &[&str],
    columns: Vec<Column>,
) -> DataTable {
    DataTable {
        kind,
        title: None,
        row_header: header.to_string(),
        fields: fields.iter().map(|f| (*f).to_string()).collect(),
        columns,
        rows: Vec::new(),
        sections: Vec::new(),
        totals: None,
        show: Show::default(),
        styles: ctx.styles.clone(),
        converted: None,
    }
}

/// The journals as one, as hledger reads several `-f` files: each file's
/// transactions, declarations and prices in order. One journal is borrowed
/// as it is; `None` for none (pre-flight never makes that).
fn merged(parsed: &[ParsedJournal]) -> Option<Cow<'_, Journal>> {
    match parsed {
        [] => None,
        [only] => Some(Cow::Borrowed(&only.journal)),
        [first, rest @ ..] => {
            let mut all = first.journal.clone();
            for next in rest.iter().map(|p| &p.journal) {
                all.transactions.extend(next.transactions.iter().cloned());
                all.data_files.extend(next.data_files.iter().cloned());
                all.time_transactions
                    .extend(next.time_transactions.iter().cloned());
                all.accounts.extend(next.accounts.iter().cloned());
                all.prices = ledgeline_core::PriceTable::concat([&all.prices, &next.prices]);
                all.commodity_tags
                    .extend(next.commodity_tags.iter().cloned());
                for (commodity, style) in &next.commodity_styles {
                    if !all.commodity_styles.iter().any(|(c, _)| c == commodity) {
                        all.commodity_styles
                            .push((commodity.clone(), style.clone()));
                    }
                }
                all.default_commodity = all
                    .default_commodity
                    .take()
                    .or_else(|| next.default_commodity.clone());
            }
            Some(Cow::Owned(all))
        }
    }
}

/// Which shared flags a command honours (see the module docs).
#[derive(Debug, Clone, Copy)]
struct Honours {
    query: bool,
    pivot: bool,
    interval: bool,
    /// Takes `cur:` terms (only), applied to its amounts.
    commodities: bool,
}

impl Honours {
    fn of(command: &NativeCommand) -> Self {
        let filters = matches!(
            command,
            NativeCommand::Aging { .. }
                | NativeCommand::Balances { .. }
                | NativeCommand::Ledger
                | NativeCommand::TrialBalance
        );
        Self {
            query: filters,
            pivot: filters,
            interval: matches!(command, NativeCommand::StatementCashflow),
            commodities: matches!(command, NativeCommand::StatementCashflow),
        }
    }
}

/// One run's reading of the spec over the journal.
pub(crate) struct Ctx<'a> {
    pub journal: &'a Journal,
    pub parsed: &'a [ParsedJournal],
    pub window: Window,
    pub query: Option<Query>,
    pub pivot: Option<String>,
    pub styles: Styles,
    account_tags: HashMap<&'a str, &'a [(String, String)]>,
}

impl<'a> Ctx<'a> {
    fn new(
        spec: &NativeSpec,
        journal: &'a Journal,
        parsed: &'a [ParsedJournal],
        today: &str,
    ) -> Result<Self, String> {
        let command = spec.to_source_string();
        let name = command.split(" -").next().unwrap_or(&command).trim();
        let name = name.split(' ').take(2).collect::<Vec<_>>().join(" ");
        let honours = Honours::of(&spec.command);
        let mut terms: Vec<String> = spec.query.clone();
        let mut pivot = None;
        let mut has_interval = false;
        for used in &spec.flags {
            match used.flag.long {
                "cleared" => terms.push("status:*".into()),
                "pending" => terms.push("status:!".into()),
                "unmarked" => terms.push("status:".into()),
                "real" => terms.push("real:1".into()),
                "pivot" => pivot = used.value.clone(),
                "date2" => {
                    return Err(format!(
                        "`{name}` doesn't read secondary dates (--date2): it is one of \
                         Reporter's own commands"
                    ));
                }
                "daily" | "weekly" | "monthly" | "quarterly" | "yearly" => has_interval = true,
                _ => {}
            }
        }
        let commodities_only = honours.commodities
            && !terms.is_empty()
            && query_of(&terms)?.is_some_and(|q| q.only_commodities());
        if !honours.query && !terms.is_empty() && !commodities_only {
            return Err(format!(
                "`{name}` takes no query terms or status flags (it reads the whole book){}; \
                 only aging, balances, ledger and trial-balance are filtered",
                if honours.commodities {
                    " except `cur:` terms, which keep it to those commodities"
                } else {
                    ""
                }
            ));
        }
        if !honours.pivot && pivot.is_some() {
            return Err(format!(
                "`{name}` takes no --pivot; only aging, balances, ledger and trial-balance do"
            ));
        }
        let window = Window::resolve(&spec.flags, today)?;
        if !honours.interval && (has_interval || window.interval.is_some()) {
            return Err(format!(
                "`{name}` has no report interval; drop -D/-W/-M/-Q/-Y (only `statement \
                 cashflow` has period columns)"
            ));
        }
        let query = query_of(&terms)?;
        Ok(Self {
            journal,
            parsed,
            window,
            query,
            pivot,
            styles: styles_of(journal),
            account_tags: account_tag_map(&journal.accounts),
        })
    }

    /// Whether the query (if any) picks this posting. Postings an auto rule
    /// generated are never picked: hledger without `--auto` has none.
    pub fn picks(&self, txn: &Transaction, posting: &Posting) -> bool {
        posting.generated.is_none()
            && self.query.as_ref().is_none_or(|query| {
                query.matches(txn, posting, &|posting: &Posting| {
                    inherited_account_tags(&posting.account, &self.account_tags)
                })
            })
    }

    /// The `--pivot` value of a posting, when pivoting: hledger's field or
    /// tag (posting, then transaction, then account declaration), empty when
    /// it has none.
    pub fn pivot_of(&self, txn: &Transaction, posting: &Posting) -> Option<String> {
        let field = self.pivot.as_deref()?;
        let text = match field {
            "code" => txn.code.clone(),
            "desc" | "description" => txn.description.clone(),
            "payee" => payee(&txn.description).to_string(),
            "note" => txn
                .description
                .split_once('|')
                .map_or(txn.description.as_str(), |(_, note)| note)
                .trim()
                .to_string(),
            "status" => match effective_status(txn, posting) {
                Status::Cleared => "*".to_string(),
                Status::Pending => "!".to_string(),
                Status::Unmarked => String::new(),
            },
            "acct" => posting.account.0.clone(),
            tag => tag_of(&posting.tags, tag)
                .or_else(|| tag_of(&txn.tags, tag))
                .map(str::to_string)
                .or_else(|| {
                    let inherited = inherited_account_tags(&posting.account, &self.account_tags);
                    tag_of(&inherited, tag).map(str::to_string)
                })
                .unwrap_or_default(),
        };
        Some(text)
    }
}

fn tag_of<'t>(tags: &'t [(String, String)], name: &str) -> Option<&'t str> {
    tags.iter()
        .find(|(tag, _)| tag == name)
        .map(|(_, value)| value.trim())
}

fn effective_status(txn: &Transaction, posting: &Posting) -> Status {
    if posting.status == Status::Unmarked {
        txn.status
    } else {
        posting.status
    }
}

/// The payee: the description before `|`, trimmed.
pub(crate) fn payee(description: &str) -> &str {
    description.split('|').next().unwrap_or_default().trim()
}

/// The query of `terms` (hledger's words, already checked by the
/// validator), or `None` for none.
fn query_of(terms: &[String]) -> Result<Option<Query>, String> {
    if terms.is_empty() {
        return Ok(None);
    }
    let quoted = terms
        .iter()
        .map(|term| match (term.contains('\''), term.contains('"')) {
            (false, _) => Ok(format!("'{term}'")),
            (true, false) => Ok(format!("\"{term}\"")),
            (true, true) => Err(format!(
                "the query term `{}` holds both kinds of quote, which Reporter's own commands \
                 can't read",
                term.escape_debug()
            )),
        })
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    let query = Query::parse(&quoted);
    match query.unsupported() {
        Some(why) => Err(format!(
            "Reporter's own commands can't read this query: {why}"
        )),
        None if !query.rows().is_empty() => Err(
            "Reporter's own commands can't read this query: change: and balance: test a \
             report's rows"
                .to_string(),
        ),
        None => Ok(Some(query)),
    }
}

/// Every commodity's display style: declared first, then as first written.
fn styles_of(journal: &Journal) -> Styles {
    let mut styles = Styles::default();
    for (commodity, style) in &journal.commodity_styles {
        styles.learn(&commodity.0, style);
    }
    for amount in journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .flat_map(|p| &p.amounts)
    {
        styles.learn(&amount.commodity.0, &amount.style);
        if let Some(cost) = &amount.cost {
            styles.learn(&cost.amount.commodity.0, &cost.amount.style);
        }
    }
    styles
}

/// A core [`MixedAmount`] as a table [`Mixed`], zeros dropped.
pub(crate) fn mixed(amount: &MixedAmount) -> Mixed {
    Mixed::new(
        amount
            .iter()
            .filter(|(_, value)| !value.is_zero())
            .map(|(commodity, value)| Quantity {
                commodity: commodity.0.clone(),
                value: *value,
            }),
    )
}

/// One amount in one commodity as a table [`Mixed`] (zero: empty).
pub(crate) fn single(commodity: &str, value: ledgeline_core::Dec) -> Mixed {
    if value.is_zero() {
        Mixed::default()
    } else {
        Mixed::new([Quantity {
            commodity: commodity.to_string(),
            value,
        }])
    }
}

/// `a + b`, commodity by commodity (an overflow keeps `a`'s figure, as
/// [`Mixed::new`] does).
pub(crate) fn add(a: &Mixed, b: &Mixed) -> Mixed {
    Mixed::new(a.quantities().iter().chain(b.quantities()).cloned())
}

/// `-a`.
pub(crate) fn negate(a: &Mixed) -> Mixed {
    Mixed::new(a.quantities().iter().map(|q| Quantity {
        commodity: q.commodity.clone(),
        value: q.value.neg().unwrap_or(q.value),
    }))
}

/// Zero quantities dropped.
pub(crate) fn nonzero(a: Mixed) -> Mixed {
    Mixed::new(
        a.quantities()
            .iter()
            .filter(|q| !q.value.is_zero())
            .cloned(),
    )
}
