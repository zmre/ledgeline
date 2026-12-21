//! hledger's reading step: the journal files of one report, each parsed on
//! its own, made into the one journal every report command reads.
//!
//! Each `-f` file is read the way hledger reads it, on its own, and the files
//! are then joined. Checked on hledger 2.0.99, 2026-12-19:
//!
//! - **Each file stands alone.** Directives (`alias`, `D`, `Y`,
//!   `decimal-mark`, `apply account`) stay in their file, which the parser
//!   already does by parsing each one separately. So do lot tracking (a sale
//!   in `b` doesn't see the lots `a` bought, nor `a`'s `lots:` tag), balance
//!   assertions (an assertion in `b` sees only `b`'s postings), `=` auto
//!   posting rules and forecasting: each file's `~` rules forecast from the
//!   day after that file's own last transaction.
//! - **Numbering.** Transactions are numbered across the files in order:
//!   each file's own transactions, timedot and timeclock entries among them
//!   where they were read, then the transactions its `~` rules forecast.
//! - **Per file, in this order:** timedot and timeclock entries join the
//!   transactions (reports of hledger's commands count them, as hledger
//!   does; Ledgeline's money views never see them); `--alias` options
//!   rename every account, after the file's own aliases and `apply account`
//!   parents ([`CliAliases`]); `--forecast` adds the forecast transactions;
//!   then [`crate::pipeline`] runs lot tracking, cost inference (with
//!   `--infer-costs`, from equity conversion postings too) and, with
//!   `--auto`, the `=` rules (which reach forecast transactions too);
//!   hledger's default checks run ([`read_checks`]: syntax it refuses,
//!   unbalanced entries, lot errors, balance assertions and `assert`
//!   directives, forecast and time entries included), a failure refusing
//!   the report, as hledger does; and `--infer-equity` adds conversion
//!   postings for costs ([`super::equity`]).
//! - **Then, joined:** with `-B`, a lot posting split across several lots
//!   is converted to cost ([`super::cost::convert_split_postings`]), as
//!   hledger prepares lot detail before any report reads the journal; with
//!   `--lots`, the lot detail hledger otherwise collapses comes back
//!   ([`crate::lots::expand_lot_detail`]): lot subaccounts, one posting
//!   per lot, balance assertion carriers.
//!
//! A CSV `include` (which hledger converts with its rules, and the parser
//! skips) is not supported yet.

use crate::hledger_check::{Outcome, read_checks};
use crate::model::{FindingKind, Journal, Tindex, Transaction};
use crate::parse::CliAliases;
use crate::report_options::{Forecast, ReportOptions};
use crate::reports::periods::add_days;

use super::CommandError;

/// How far ahead `--forecast` with no end looks, in days from today:
/// hledger's default (2.0.99 forecasts through today + 179 days).
const FORECAST_DAYS: i64 = 180;

/// The journal a report over `files` reads (each file as the parser read it,
/// on its own, in `-f` order), with `options`' `--alias`, `--auto` and
/// `--forecast` applied.
///
/// # Errors
/// [`CommandError::Invalid`] where hledger refuses the journal or an option;
/// [`CommandError::Unsupported`] for a construct this engine can't read yet.
pub fn load(files: &[&Journal], options: &ReportOptions) -> Result<Journal, CommandError> {
    let aliases = CliAliases::parse(&options.aliases).map_err(CommandError::Invalid)?;
    let mut joined: Option<Journal> = None;
    let mut numbered: u32 = 0;
    for raw in files {
        refuse_csv_include(raw)?;
        let mut file = with_time_entries(raw);
        if !aliases.is_empty() {
            rename_accounts(&mut file, &aliases)?;
        }
        if let Some(forecast) = &options.forecast {
            add_forecast(&mut file, forecast, options)?;
        }
        let mut file = if options.infer_costs {
            crate::pipeline::processed_journal_inferring_costs(&file, options.auto)
        } else {
            crate::pipeline::processed_journal(&file, options.auto)
        };
        match read_checks(&file, &options.today) {
            Outcome::Pass => {}
            Outcome::Fail(problem) => return Err(CommandError::Invalid(problem.to_string())),
            Outcome::Unchecked(why) => return Err(CommandError::Unsupported(why)),
        }
        super::equity::add_conversion_postings(&mut file, options)?;
        for txn in &mut file.transactions {
            numbered += 1;
            txn.index = Tindex(numbered);
        }
        joined = Some(match joined {
            None => file,
            Some(so_far) => join(so_far, file),
        });
    }
    let mut journal = joined
        .ok_or_else(|| CommandError::Invalid("a report needs at least one journal".to_string()))?;
    super::cost::convert_split_postings(&mut journal, options)?;
    if options.lots {
        crate::lots::expand_lot_detail(&mut journal);
    }
    Ok(journal)
}

/// A CSV file included as a journal: hledger converts it with its rules,
/// and the parser skips it.
fn refuse_csv_include(journal: &Journal) -> Result<(), CommandError> {
    match journal
        .findings
        .iter()
        .find(|finding| finding.kind == FindingKind::CsvInclude)
    {
        Some(finding) => Err(CommandError::Unsupported(format!(
            "a CSV file included as a journal ({}:{})",
            finding.source_file.display(),
            finding.line
        ))),
        None => Ok(()),
    }
}

/// `raw` with its timedot and timeclock entries among its transactions, in
/// the order they were read (see [`Journal::time_transactions`]).
fn with_time_entries(raw: &Journal) -> Journal {
    let mut file = raw.clone();
    if file.time_transactions.is_empty() {
        return file;
    }
    let regular = std::mem::take(&mut file.transactions);
    let mut time = std::mem::take(&mut file.time_transactions)
        .into_iter()
        .peekable();
    let mut read_order: Vec<Transaction> = Vec::with_capacity(regular.len() + time.len());
    for (read_before, txn) in regular.into_iter().enumerate() {
        let read_before = u32::try_from(read_before).unwrap_or(u32::MAX);
        read_order.extend(std::iter::from_fn(|| {
            time.next_if(|entry| entry.index.0 <= read_before)
        }));
        read_order.push(txn);
    }
    read_order.extend(time);
    file.transactions = read_order;
    file
}

/// Every account name in `journal` through the `--alias` options.
fn rename_accounts(journal: &mut Journal, aliases: &CliAliases) -> Result<(), CommandError> {
    let rename = |name: &mut String| -> Result<(), CommandError> {
        *name = aliases.apply(name).map_err(CommandError::Invalid)?;
        Ok(())
    };
    for posting in journal
        .transactions
        .iter_mut()
        .flat_map(|txn| txn.postings.iter_mut())
        .chain(
            journal
                .periodic_transactions
                .iter_mut()
                .flat_map(|rule| rule.postings.iter_mut()),
        )
    {
        rename(&mut posting.account.0)?;
    }
    for posting in journal
        .auto_rules
        .iter_mut()
        .flat_map(|rule| rule.postings.iter_mut())
    {
        rename(&mut posting.account)?;
    }
    for declaration in &mut journal.accounts {
        rename(&mut declaration.name.0)?;
    }
    Ok(())
}

/// The days `--forecast` generates transactions on for `file`, `[begin,
/// end)`, as hledger 2.0.99 chooses them:
///
/// - **begin:** the `--forecast` period's own start; else the later of the
///   report's start and the day after the file's last transaction or
///   posting date (a posting's `date:` tag counts; secondary dates don't);
///   else whichever of those there is; else today. An explicit start may
///   fall before that last date; the report's start never moves the
///   forecast earlier. Checked on hledger 2.0.99, 2026-12-20: a file of `~`
///   rules alone, read with `-b 2021-02-01`, forecasts from that day.
/// - **end:** the `--forecast` period's own end; else the report's end;
///   else 180 days after today.
fn forecast_span(file: &Journal, forecast: &Forecast, options: &ReportOptions) -> (String, String) {
    let after_last = file
        .transactions
        .iter()
        .flat_map(|txn| {
            std::iter::once(txn.date.as_str())
                .chain(txn.postings.iter().filter_map(|p| p.date.as_deref()))
        })
        .max()
        .map(|last| add_days(last, 1));
    let begin = match (&forecast.begin, after_last, &options.begin) {
        (Some(begin), _, _) => begin.clone(),
        (None, Some(after_last), Some(report)) => after_last.max(report.clone()),
        (None, Some(after_last), None) => after_last,
        (None, None, Some(report)) => report.clone(),
        (None, None, None) => options.today.clone(),
    };
    let end = forecast
        .end
        .clone()
        .or_else(|| options.end.clone())
        .unwrap_or_else(|| add_days(&options.today, FORECAST_DAYS));
    (begin, end)
}

/// `file` with the transactions its `~` rules forecast appended.
fn add_forecast(
    file: &mut Journal,
    forecast: &Forecast,
    options: &ReportOptions,
) -> Result<(), CommandError> {
    if file.periodic_transactions.is_empty() {
        return Ok(());
    }
    let (begin, end) = forecast_span(file, forecast, options);
    if begin >= end {
        return Ok(());
    }
    let generated =
        crate::reports::budget::forecast_rule_transactions(file, &begin, &add_days(&end, -1))
            .map_err(|error| CommandError::Invalid(error.to_string()))?;
    file.transactions.extend(generated);
    Ok(())
}

/// `later` added after `so_far`: its transactions, declarations and prices.
/// A commodity's style and an account's declaration are the first file's
/// that has one.
fn join(mut so_far: Journal, later: Journal) -> Journal {
    so_far.transactions.extend(later.transactions);
    so_far.source_files.extend(later.source_files);
    so_far
        .periodic_transactions
        .extend(later.periodic_transactions);
    so_far.auto_rules.extend(later.auto_rules);
    for declaration in later.accounts {
        if !so_far.accounts.iter().any(|d| d.name == declaration.name) {
            so_far.accounts.push(declaration);
        }
    }
    so_far.aliases.extend(later.aliases);
    for (commodity, style) in later.commodity_styles {
        if !so_far.commodity_styles.iter().any(|(c, _)| *c == commodity) {
            so_far.commodity_styles.push((commodity, style));
        }
    }
    so_far.commodity_tags.extend(later.commodity_tags);
    so_far.commodity_aliases.extend(later.commodity_aliases);
    so_far.assert_rules.extend(later.assert_rules);
    so_far.prices = crate::price_table::PriceTable::concat([&so_far.prices, &later.prices]);
    so_far.default_commodity = so_far.default_commodity.or(later.default_commodity);
    so_far
}

/// The journal's account types, as hledger's `type:` query reads them
/// (`journalAccountType`): an account's declared type, else its nearest
/// declared ancestor's, else the type its name implies unless some account
/// declares that type, else its parent's such type, else (no type found up
/// the tree) the type its name implies. Checked on hledger 2.0.99,
/// 2026-12-19: with `assets:bank:checking` declared `type: C`,
/// `assets:bank:savings` is no longer Cash but Asset; when `type: A` is
/// declared too it is Cash again.
pub(crate) fn account_types(journal: &Journal) -> crate::lots::config::Config {
    crate::lots::config::Config::from_parts(
        &journal.transactions,
        &journal.accounts,
        &journal.commodity_tags,
    )
}

/// hledger's `journalAccountForType`: the first account declared with type
/// `account_type`, else the first by name of that type in the account tree
/// (parents the journal only implies included: written
/// `equity:conversion:€-$` makes `equity:conversion` the first), else
/// `default`.
pub(crate) fn account_for_type(
    journal: &Journal,
    types: &crate::lots::config::Config,
    account_type: crate::lots::config::AcctType,
    default: &str,
) -> String {
    use crate::lots::config::AcctType;
    let declared = journal.accounts.iter().find(|declaration| {
        declaration
            .tags
            .iter()
            .find(|(name, _)| name == "type")
            .and_then(|(_, value)| AcctType::parse(value))
            == Some(account_type)
    });
    if let Some(declaration) = declared {
        return declaration.name.0.clone();
    }
    journal
        .accounts
        .iter()
        .map(|declaration| declaration.name.0.as_str())
        .chain(journal.transactions.iter().flat_map(|txn| {
            txn.postings
                .iter()
                .map(|posting| posting.account.0.as_str())
        }))
        .flat_map(|name| {
            name.match_indices(':')
                .map(move |(at, _)| &name[..at])
                .chain(std::iter::once(name))
        })
        .filter(|name| types.account_type(name) == Some(account_type))
        .min()
        .map_or_else(|| default.to_string(), str::to_string)
}
