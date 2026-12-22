//! hledger 2's `assert` directives, checked as diagnostics.
//!
//! ```text
//! assert (none|some)[ PERIODEXPR][  QUERY]
//!   skip DATE_OR_PERIOD  ; why
//! ```
//!
//! The parser stores each rule ([`AssertRule`]); this module checks them the
//! way the hledger 2.0 manual ("How assert rules work") describes and the 2.0
//! binary behaves — every expectation in the tests was checked against it on
//! the same journal, 2026-12-04 — and a failing rule becomes an `assert-rule`
//! diagnostic, as a failing balance assertion becomes an `assertion` one. The
//! book always opens; hledger 2 would refuse to read it.
//!
//! # How a rule is checked
//!
//! 1. **Select postings.** The query's ordinary terms select postings as
//!    [`crate::query`] reads them (amounts in their own commodities, costs
//!    ignored). `type:` selects by account type, a subtype counting as its
//!    parent (`type:A` takes a `C` cash account). `date:` terms do not select:
//!    they limit the report period. `depth:N` clips account names, merging
//!    subaccounts into their parent (`depth:0` folds everything into one row).
//! 2. **Rows.** Without a `balance:` or `change:` term, the rows are the
//!    selected postings themselves. With one, they are per (clipped) account:
//!    its change in the period and its balance at the period's end (all earlier
//!    selected postings included). A `balance:` term also brings in accounts
//!    whose postings are all earlier.
//! 3. **Filter.** `balance:`/`change:` test the row like `amt:` tests a posting:
//!    a plain number by magnitude, a signed one by sign; with a commodity
//!    (`balance:<-$5000`) only that commodity, otherwise any.
//! 4. **Test.** `none` fails a period with a row; `some` one without.
//!
//! With no period expression there is one checkpoint, the whole journal (or
//! the `date:` span). With one, every period of it from the first selected
//! posting (or the `from` date) to the last (or the `to` date) is a
//! checkpoint. A `skip` line skips a checkpoint when one of its dates falls in
//! what the checkpoint examines: the period's last day for a `balance:`-only
//! rule, any day of it otherwise.
//!
//! # What is not checked
//!
//! A rule Ledgeline cannot evaluate is never guessed at: it becomes an
//! `assert-rule` WARNING naming what stopped it. That covers `any:`, `all:`,
//! `expr:`, `date2:` and `find:` terms; `depth:REGEX=N`; a negated
//! `balance:`/`change:`; a period other than one of the five plain intervals;
//! and relative dates beyond `today`, `this/last/next month` and
//! `this/last/next year` (resolved against the caller's today).
//!
//! Unlike hledger, which stops at the first failing rule, every rule is
//! checked and every failure reported.

use crate::decimal::Dec;
use crate::model::{AssertMode, AssertRule, Commodity, Journal, Posting, Transaction};
use crate::query::Query;
use crate::reports::account_types::{
    AccountType, account_decls, declared_types, resolve_account_type, root_type,
};
use crate::reports::periods::{
    Interval, add_days, add_months, bucket_end, bucket_key, bucket_start,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// How many failing periods a message names before "and N more", as hledger.
const PERIODS_SHOWN: usize = 5;
/// How many rows a message lists before "...and N more.", as hledger.
const ROWS_SHOWN: usize = 10;

/// One rule that failed, or that Ledgeline could not check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertRuleCheck {
    /// Index into [`Journal::assert_rules`].
    pub rule: usize,
    /// `Failed` is an error; `Unchecked` a warning.
    pub outcome: AssertOutcome,
    /// hledger-style text: the rule, then what failed or why it wasn't checked.
    pub message: String,
}

/// What happened to a rule that did not simply pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertOutcome {
    /// The rule is broken.
    Failed,
    /// Ledgeline can't evaluate it (hledger 2 can).
    Unchecked,
}

/// Check every assert rule in `journal`, returning the ones that failed or
/// could not be checked, in file order. `today` (ISO) resolves relative dates.
#[must_use]
pub fn check_assert_rules(journal: &Journal, today: &str) -> Vec<AssertRuleCheck> {
    if journal.assert_rules.is_empty() {
        return Vec::new();
    }
    let context = Context::new(journal);
    journal
        .assert_rules
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            let (outcome, detail) = match check(rule, &context, today) {
                Ok(None) => return None,
                Ok(Some(failure)) => (AssertOutcome::Failed, failure),
                Err(why) => (
                    AssertOutcome::Unchecked,
                    format!(
                        "Ledgeline can't check this assert rule yet ({why}); hledger 2 checks it."
                    ),
                ),
            };
            Some(AssertRuleCheck {
                rule: index,
                outcome,
                message: format!("{}\n\n{detail}", rule_text(rule)),
            })
        })
        .collect()
}

/// The rule as hledger quotes it.
fn rule_text(rule: &AssertRule) -> String {
    let mode = match rule.mode {
        AssertMode::None => "none",
        AssertMode::Some => "some",
    };
    let period = rule
        .period
        .as_ref()
        .map(|period| format!(" {}", period.raw))
        .unwrap_or_default();
    let query = if rule.query.is_empty() {
        String::new()
    } else {
        format!("  {}", rule.query)
    };
    format!("assert {mode}{period}{query}")
}

/// What every rule needs from the journal, computed once.
struct Context<'j> {
    journal: &'j Journal,
    declared: BTreeMap<String, AccountType>,
    account_tags: std::collections::HashMap<&'j str, &'j [(String, String)]>,
    styles: BTreeMap<&'j Commodity, &'j crate::model::AmountStyle>,
}

impl<'j> Context<'j> {
    fn new(journal: &'j Journal) -> Self {
        Self {
            journal,
            declared: declared_types(&account_decls(journal)),
            account_tags: crate::wire::account_tag_map(&journal.accounts),
            styles: crate::assertions::display_styles(journal),
        }
    }

    fn render(&self, amounts: &BTreeMap<Commodity, Dec>) -> String {
        if amounts.is_empty() {
            return "0".to_string();
        }
        amounts
            .iter()
            .map(|(commodity, quantity)| self.render_one(commodity, *quantity))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn render_one(&self, commodity: &Commodity, quantity: Dec) -> String {
        match self.styles.get(commodity) {
            Some(style) => crate::assertions::render_amount(
                quantity.rounded(style.precision).unwrap_or(quantity),
                commodity,
                style,
            ),
            None => format!(
                "{} {}",
                crate::view::wire::plain_decimal(quantity),
                commodity.0
            ),
        }
    }
}

/// A `balance:`/`change:` term.
#[derive(Debug, Clone)]
struct RowTest {
    /// `balance:` (true) or `change:`.
    balance: bool,
    accept: Vec<Ordering>,
    signed: bool,
    number: Dec,
    commodity: Option<Commodity>,
}

impl RowTest {
    fn accepts(&self, amounts: &BTreeMap<Commodity, Dec>) -> bool {
        let test = |quantity: Dec| {
            let compared = if self.signed {
                Ok(quantity)
            } else {
                quantity.abs()
            };
            compared.is_ok_and(|q| self.accept.contains(&q.cmp(&self.number)))
        };
        match &self.commodity {
            Some(commodity) => test(amounts.get(commodity).copied().unwrap_or_else(Dec::zero)),
            None if amounts.is_empty() => test(Dec::zero()),
            None => amounts.values().any(|quantity| test(*quantity)),
        }
    }
}

/// A rule's query, split into what selects postings and what shapes rows.
struct Plan {
    query: Query,
    /// `type:` letters, each with whether it is negated.
    types: Vec<(bool, Vec<char>)>,
    tests: Vec<RowTest>,
    depth: Option<usize>,
    /// `[start, end)` from `date:` terms.
    start: Option<String>,
    end: Option<String>,
}

fn plan(raw: &str) -> Result<Plan, String> {
    let mut kept: Vec<String> = Vec::new();
    let mut plan = Plan {
        query: Query::parse(""),
        types: Vec::new(),
        tests: Vec::new(),
        depth: None,
        start: None,
        end: None,
    };
    for token in crate::query::tokens(raw)? {
        let mut negated = false;
        let mut rest = token.as_str();
        while let Some(after) = rest.strip_prefix("not:") {
            negated = !negated;
            rest = after;
        }
        // `::` is `find:`'s short form.
        let (prefix, value) = match rest.strip_prefix("::") {
            Some(value) => ("find", value),
            None => rest.split_once(':').unwrap_or(("", rest)),
        };
        match (prefix, negated) {
            ("balance" | "change", true) => {
                return Err(format!("a negated `{prefix}:` term"));
            }
            ("balance" | "change", false) => plan.tests.push(row_test(prefix, value)?),
            ("depth", false) => {
                plan.depth = Some(value.parse().map_err(|_| format!("`depth:{value}`"))?);
            }
            ("date", false) => {
                let (start, end) = crate::parse::date_query_bounds(value)
                    .ok_or_else(|| format!("the date term `date:{value}`"))?;
                plan.start = later(plan.start.take(), start);
                plan.end = earlier(plan.end.take(), end);
            }
            ("type", _) => plan.types.push((negated, type_letters(value)?)),
            ("any" | "all" | "expr" | "date2" | "find", _) => {
                return Err(format!("`{prefix}:` terms"));
            }
            _ => kept.push(quoted(&token)),
        }
    }
    plan.query = Query::parse(&kept.join(" "));
    if let Some(why) = plan.query.unsupported() {
        return Err(why.to_string());
    }
    Ok(plan)
}

/// A token as a query term again, quoted when it holds whitespace.
fn quoted(token: &str) -> String {
    if !token.contains(char::is_whitespace) {
        token.to_string()
    } else if token.contains('\'') {
        format!("\"{token}\"")
    } else {
        format!("'{token}'")
    }
}

fn type_letters(value: &str) -> Result<Vec<char>, String> {
    let letters: Vec<char> = value.chars().map(|c| c.to_ascii_uppercase()).collect();
    if letters.is_empty() || !letters.iter().all(|c| "ALERXCVG".contains(*c)) {
        return Err(format!("the account type term `type:{value}`"));
    }
    Ok(letters)
}

/// Whether `ty` is one of `letters`, a subtype counting as its parent.
fn type_matches(ty: Option<AccountType>, letters: &[char]) -> bool {
    let Some(ty) = ty else {
        return false;
    };
    let letter = |ty: AccountType| match ty {
        AccountType::Asset => 'A',
        AccountType::Liability => 'L',
        AccountType::Equity => 'E',
        AccountType::Revenue => 'R',
        AccountType::Expense => 'X',
        AccountType::Cash => 'C',
        AccountType::Conversion => 'V',
        AccountType::Gain => 'G',
    };
    letters.contains(&letter(ty)) || letters.contains(&letter(root_type(ty)))
}

/// `balance:` / `change:` `[<|<=|>|>=|=]N[COMMODITY]`.
fn row_test(prefix: &str, value: &str) -> Result<RowTest, String> {
    let refuse = || format!("`{prefix}:{value}`");
    let (accept, amount) = [
        ("<=", vec![Ordering::Less, Ordering::Equal]),
        (">=", vec![Ordering::Greater, Ordering::Equal]),
        ("<", vec![Ordering::Less]),
        (">", vec![Ordering::Greater]),
        ("=", vec![Ordering::Equal]),
    ]
    .into_iter()
    .find_map(|(op, accept)| value.strip_prefix(op).map(|rest| (accept, rest)))
    .unwrap_or((vec![Ordering::Equal], value));
    let amount = amount.trim();
    // `-$5000`, `$-5000`, `+10000`, `-500 EUR`: a sign anywhere makes the test
    // signed; a plain number compares magnitudes.
    let negative = amount.contains('-');
    let unsigned: String = amount.chars().filter(|c| !matches!(c, '-' | '+')).collect();
    let (symbol, number) = crate::parse::split_amount_token(&unsigned).map_err(|_| refuse())?;
    let magnitude = Dec::parse(&number, '.').map_err(|_| refuse())?;
    let number = if negative {
        magnitude.neg().map_err(|_| refuse())?
    } else {
        magnitude
    };
    Ok(RowTest {
        balance: prefix == "balance",
        accept,
        signed: negative || amount.contains('+') || number.is_zero(),
        number,
        commodity: (!symbol.is_empty()).then_some(Commodity(symbol)),
    })
}

fn later(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn earlier(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// One selected posting.
struct Selected<'j> {
    date: &'j str,
    txn: &'j Transaction,
    posting: &'j Posting,
    /// Its account, clipped to the rule's depth.
    account: String,
}

/// One checkpoint: `[start, end)` and its label.
struct Checkpoint {
    label: Option<String>,
    start: String,
    end: String,
}

/// `Ok(None)` when `rule` passes, `Ok(Some(why))` when it fails, `Err(why)`
/// when it can't be checked.
fn check(rule: &AssertRule, context: &Context<'_>, today: &str) -> Result<Option<String>, String> {
    let plan = plan(&rule.query)?;
    let selected = select(&plan, context);
    let (interval, period_start, period_end) = match &rule.period {
        None => (None, None, None),
        Some(period) => {
            let resolved = resolve_relative(&period.raw, today)?;
            let spec = crate::parse::parse_period_spec(&resolved);
            let interval = match spec.kind {
                crate::model::PeriodKind::Every {
                    unit,
                    multiplier: 1,
                } => Some(match unit {
                    crate::model::PeriodExpr::Daily => Interval::Daily,
                    crate::model::PeriodExpr::Weekly => Interval::Weekly,
                    crate::model::PeriodExpr::Monthly => Interval::Monthly,
                    crate::model::PeriodExpr::Quarterly => Interval::Quarterly,
                    crate::model::PeriodExpr::Yearly => Interval::Yearly,
                }),
                crate::model::PeriodKind::Once => None,
                _ => return Err(format!("the period `{}`", period.raw)),
            };
            (interval, spec.start, spec.end)
        }
    };
    let start = later(period_start, plan.start.clone());
    let end = earlier(period_end, plan.end.clone());
    // The checkpoints span the journal (its first to its last posting date,
    // as `bal -p INTERVAL` would), cut by the period's and `date:` bounds.
    let dates = || {
        context.journal.transactions.iter().flat_map(|txn| {
            txn.postings
                .iter()
                .map(move |posting| posting.date.as_deref().unwrap_or(&txn.date))
        })
    };
    let first = start.clone().or_else(|| dates().min().map(str::to_string));
    let last_exclusive = end
        .clone()
        .or_else(|| dates().max().map(|date| add_days(date, 1)));
    let checkpoints = match (interval, &first, &last_exclusive) {
        (Some(interval), Some(first), Some(last)) => buckets(interval, first, last),
        (Some(_), _, _) => Vec::new(),
        (None, _, _) => vec![Checkpoint {
            label: None,
            start: first.clone().unwrap_or_default(),
            end: last_exclusive
                .clone()
                .unwrap_or_else(|| "9999-12-31".to_string()),
        }],
    };
    let skips = rule
        .skips
        .iter()
        .map(|skip| {
            let resolved = resolve_relative(&skip.period, today)?;
            crate::parse::date_query_bounds(&resolved)
                .ok_or_else(|| format!("the skip period `{}`", skip.period))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let balance_only = plan.tests.iter().all(|test| test.balance) && !plan.tests.is_empty();

    let mut failed: Vec<(Option<String>, Vec<Row>)> = Vec::new();
    // One sweep in date order: `prior` holds each account's balance from the
    // selected postings before the current checkpoint, so no checkpoint
    // re-reads the postings before it (a daily rule over years of books).
    let mut prior: BTreeMap<&str, Sums> = BTreeMap::new();
    let mut cursor = 0;
    for checkpoint in &checkpoints {
        while let Some(earlier) = selected
            .get(cursor)
            .filter(|s| s.date < checkpoint.start.as_str())
        {
            add_into(
                prior.entry(earlier.account.as_str()).or_default(),
                earlier.posting,
            );
            cursor += 1;
        }
        let period_end =
            cursor + selected[cursor..].partition_point(|s| s.date < checkpoint.end.as_str());
        let period = &selected[cursor..period_end];
        // What the checkpoint examines: its last day, or every day of it.
        let examined_from = if balance_only {
            add_days(&checkpoint.end, -1)
        } else {
            checkpoint.start.clone()
        };
        let skipped = skips.iter().any(|(from, to)| {
            from.as_deref().is_none_or(|f| f < checkpoint.end.as_str())
                && to.as_deref().is_none_or(|t| t > examined_from.as_str())
        });
        if skipped {
            continue;
        }
        let rows = rows(&plan, period, &prior, context);
        let broken = match rule.mode {
            AssertMode::None => !rows.is_empty(),
            AssertMode::Some => rows.is_empty(),
        };
        if broken {
            failed.push((checkpoint.label.clone(), rows));
        }
    }
    if failed.is_empty() {
        return Ok(None);
    }
    Ok(Some(failure_message(
        rule.mode,
        &plan,
        &checkpoints,
        &failed,
        &start,
        &end,
    )))
}

/// The selected postings, in date order.
fn select<'j>(plan: &Plan, context: &Context<'j>) -> Vec<Selected<'j>> {
    let mut selected: Vec<Selected<'j>> = context
        .journal
        .transactions
        .iter()
        .flat_map(|txn| txn.postings.iter().map(move |posting| (txn, posting)))
        // An `=` rule's output is not checked (hledger's `check` runs without
        // `--auto`); lot tracking's gain legs are, as hledger 2 makes them on
        // every read.
        .filter(|(_, posting)| {
            posting
                .generated
                .as_deref()
                .is_none_or(|generated| generated.rule().is_none())
        })
        .filter(|(txn, posting)| {
            plan.query.matches(txn, posting, &|posting: &Posting| {
                crate::wire::inherited_account_tags(&posting.account, &context.account_tags)
            })
        })
        .filter(|(_, posting)| {
            plan.types.iter().all(|(negated, letters)| {
                let ty = resolve_account_type(&posting.account.0, &context.declared);
                type_matches(ty, letters) != *negated
            })
        })
        .map(|(txn, posting)| Selected {
            date: posting.date.as_deref().unwrap_or(&txn.date),
            txn,
            posting,
            account: clip(&posting.account.0, plan.depth),
        })
        .collect();
    selected.sort_by(|a, b| a.date.cmp(b.date));
    selected
}

/// `account` clipped to `depth` parts; `depth:0` is one row for everything.
fn clip(account: &str, depth: Option<usize>) -> String {
    match depth {
        Some(0) => "(total)".to_string(),
        Some(depth) => account.split(':').take(depth).collect::<Vec<_>>().join(":"),
        None => account.to_string(),
    }
}

/// Every `interval` period from the one holding `first` to the one holding
/// the day before `end`, clipped to `[first, end)`.
fn buckets(interval: Interval, first: &str, end: &str) -> Vec<Checkpoint> {
    let mut out = Vec::new();
    let mut key = bucket_key(first, interval);
    // A bound on the walk: a daily rule over 2000 years is not a rule.
    for _ in 0..800_000 {
        let (Ok(bucket_from), Ok(bucket_to)) = (bucket_start(&key), bucket_end(&key)) else {
            break;
        };
        if bucket_from.as_str() >= end {
            break;
        }
        let bucket_to = add_days(&bucket_to, 1);
        out.push(Checkpoint {
            label: Some(hledger_label(&key, interval)),
            start: bucket_from.max(first.to_string()),
            end: bucket_to.clone().min(end.to_string()),
        });
        key = bucket_key(&bucket_to, interval);
    }
    out
}

/// hledger's period label: `2026-02-03`, `2026-W06`, `2026-02`, `2026Q1`,
/// `2026`.
fn hledger_label(key: &str, interval: Interval) -> String {
    match interval {
        Interval::Quarterly => key.replace("-Q", "Q"),
        _ => key.to_string(),
    }
}

/// One row of a failure message: its cells, the amounts last.
type Row = Vec<String>;

/// Amounts per commodity.
type Sums = BTreeMap<Commodity, Dec>;

/// Add `posting`'s amounts into `sums`.
fn add_into(sums: &mut Sums, posting: &Posting) {
    for amount in &posting.amounts {
        let entry = sums
            .entry(amount.commodity.clone())
            .or_insert_with(Dec::zero);
        *entry = entry.add(amount.quantity).unwrap_or(*entry);
    }
}

/// `sums` without its zero commodities.
fn nonzero(mut sums: Sums) -> Sums {
    sums.retain(|_, quantity| !quantity.is_zero());
    sums
}

/// The rows a checkpoint has, already filtered by the row tests, as cells:
/// `date, description, account, amount` for a posting; `account, change` /
/// `account, balance` / `account, change, balance` for an account. `period`
/// is the selected postings in the checkpoint; `prior` every account's
/// balance before it.
fn rows(
    plan: &Plan,
    period: &[Selected<'_>],
    prior: &BTreeMap<&str, Sums>,
    context: &Context<'_>,
) -> Vec<Row> {
    if plan.tests.is_empty() {
        return period
            .iter()
            .map(|s| {
                let mut amounts = Sums::new();
                add_into(&mut amounts, s.posting);
                vec![
                    s.date.to_string(),
                    s.txn.description.clone(),
                    s.posting.account.0.clone(),
                    context.render(&nonzero(amounts)),
                ]
            })
            .collect();
    }
    let has_balance = plan.tests.iter().any(|test| test.balance);
    let has_change = plan.tests.iter().any(|test| !test.balance);
    let mut changes: BTreeMap<&str, Sums> = BTreeMap::new();
    for s in period {
        add_into(changes.entry(s.account.as_str()).or_default(), s.posting);
    }
    let accounts: BTreeSet<&str> = changes
        .keys()
        .copied()
        .chain(prior.keys().copied().filter(|_| has_balance))
        .collect();
    accounts
        .into_iter()
        .filter_map(|account| {
            let change = changes.get(account).cloned().unwrap_or_default();
            let mut balance = prior.get(account).cloned().unwrap_or_default();
            for (commodity, quantity) in &change {
                let entry = balance.entry(commodity.clone()).or_insert_with(Dec::zero);
                *entry = entry.add(*quantity).unwrap_or(*entry);
            }
            let (change, balance) = (nonzero(change), nonzero(balance));
            plan.tests
                .iter()
                .all(|test| test.accepts(if test.balance { &balance } else { &change }))
                .then(|| {
                    let mut row = vec![account.to_string()];
                    if has_change {
                        row.push(context.render(&change));
                    }
                    if has_balance {
                        row.push(context.render(&balance));
                    }
                    row
                })
        })
        .collect()
}

/// `rows` laid out as hledger lays them out: two spaces between columns,
/// text padded on the right, the trailing `amounts` columns right-aligned,
/// each line indented two spaces.
fn table(rows: &[Row], amounts: usize) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width = |column: usize| {
        rows.iter()
            .filter_map(|row| row.get(column))
            .map(|cell| cell.chars().count())
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = (0..columns).map(width).collect();
    rows.iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(column, cell)| {
                    let pad = widths[column];
                    if column + amounts >= row.len() {
                        format!("{cell:>pad$}")
                    } else if column + 1 == row.len() {
                        cell.clone()
                    } else {
                        format!("{cell:<pad$}")
                    }
                })
                .collect();
            format!("  {}", cells.join("  "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// hledger 2's wording for a failed rule.
fn failure_message(
    mode: AssertMode,
    plan: &Plan,
    checkpoints: &[Checkpoint],
    failed: &[(Option<String>, Vec<Row>)],
    start: &Option<String>,
    end: &Option<String>,
) -> String {
    let periodic = checkpoints.first().is_some_and(|c| c.label.is_some());
    let headline = if !periodic {
        match (start, end) {
            (None, None) => {
                "This assert directive failed (checked over the whole journal)".to_string()
            }
            _ => format!(
                "This assert directive failed (checked over the period {})",
                span_label(start, end)
            ),
        }
    } else if checkpoints.len() == 1 {
        format!(
            "This assert directive failed for the period {}",
            failed[0].0.as_deref().unwrap_or_default()
        )
    } else {
        let labels: Vec<&str> = failed
            .iter()
            .filter_map(|(label, _)| label.as_deref())
            .collect();
        let shown = labels
            .iter()
            .take(PERIODS_SHOWN)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let more = labels.len().saturating_sub(PERIODS_SHOWN);
        let tail = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        format!(
            "This assert directive failed in {} of {} periods: {shown}{tail}",
            failed.len(),
            checkpoints.len()
        )
    };
    if mode == AssertMode::Some {
        return if !periodic || checkpoints.len() == 1 {
            format!("{headline}: no postings matched.")
        } else if failed.len() == 1 {
            format!("{headline}.\nNo postings matched in that period.")
        } else {
            format!("{headline}.\nNo postings matched in those periods.")
        };
    }
    let (kind, amounts) = match (
        plan.tests.iter().any(|t| !t.balance),
        plan.tests.iter().any(|t| t.balance),
    ) {
        (false, false) => ("These postings matched:", 1),
        (true, true) => ("These accounts matched (change, balance):", 2),
        (true, false) => ("These changes matched:", 1),
        (false, true) => ("These balances matched:", 1),
    };
    // Account rows of a periodic rule say which period they are from; a
    // posting row has its date already.
    let labelled = periodic && !plan.tests.is_empty();
    let rows: Vec<Row> = failed
        .iter()
        .flat_map(|(label, rows)| {
            rows.iter().map(move |row| match label {
                Some(label) if labelled => std::iter::once(label.clone())
                    .chain(row.iter().cloned())
                    .collect(),
                _ => row.clone(),
            })
        })
        .collect();
    let shown = &rows[..rows.len().min(ROWS_SHOWN)];
    let more = rows.len().saturating_sub(ROWS_SHOWN);
    let mut text = format!("{headline}.\n{kind}\n{}", table(shown, amounts));
    if more > 0 {
        text.push_str(&format!("\n  ...and {more} more."));
    }
    text
}

/// A `date:` span as hledger names it: a month, a year, or `FROM..TO`.
fn span_label(start: &Option<String>, end: &Option<String>) -> String {
    match (start.as_deref(), end.as_deref()) {
        (Some(from), Some(to)) if from.ends_with("-01-01") && add_months(from, 12) == to => {
            from[..4].to_string()
        }
        (Some(from), Some(to)) if from.ends_with("-01") && add_months(from, 1) == to => {
            from[..7].to_string()
        }
        (from, to) => format!("{}..{}", from.unwrap_or(""), to.unwrap_or("")),
    }
}

/// `text` with the relative dates Ledgeline understands replaced by absolute
/// ones as of `today`: `today`, `this/last/next month`, `this/last/next
/// year` (also written as one word, `thismonth`). Anything else relative is
/// refused.
fn resolve_relative(text: &str, today: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    let month = |offset: i64| add_months(&format!("{}-01", &today[..7]), offset)[..7].to_string();
    let year = |offset: i64| {
        let y: i64 = today[..4].parse().unwrap_or(1970);
        format!("{:04}", y + offset)
    };
    let replacements = [
        ("this month", month(0)),
        ("thismonth", month(0)),
        ("last month", month(-1)),
        ("lastmonth", month(-1)),
        ("next month", month(1)),
        ("nextmonth", month(1)),
        ("this year", year(0)),
        ("thisyear", year(0)),
        ("last year", year(-1)),
        ("lastyear", year(-1)),
        ("next year", year(1)),
        ("nextyear", year(1)),
        ("today", today.to_string()),
    ];
    let resolved = replacements
        .iter()
        .fold(lower, |text, (word, date)| text.replace(word, date));
    // What is still relative: a named day or a this/last/next phrase not
    // replaced above, an `ago`, or a signed offset (`-7 days`).
    let named = ["yesterday", "tomorrow", "this ", "last ", "next ", " ago"]
        .iter()
        .any(|word| resolved.contains(word));
    let signed_offset = resolved.split_whitespace().any(|word| {
        word.starts_with(['-', '+']) && word[1..].starts_with(|c: char| c.is_ascii_digit())
    });
    if named || signed_offset {
        Err(format!("the relative date in `{text}`"))
    } else {
        Ok(resolved)
    }
}

/// Today's date in UTC, ISO `YYYY-MM-DD`, for the diagnostics callers that
/// have no clock of their own.
#[must_use]
pub fn today_utc() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    crate::reports::periods::iso_from_days(i64::try_from(seconds / 86_400).unwrap_or(0))
}
