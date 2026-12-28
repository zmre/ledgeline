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
//!   day after that file's own last transaction. So do the tags postings
//!   inherit from `account` and `commodity` directives
//!   ([`crate::wire::settle_inherited_tags`]). Account types are each file's
//!   too, but then joined by account: the last file to find a type for one
//!   gives it for every file ([`NamedTypes::join`]).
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
//! CSV data an `include` names is read by the parser, as hledger reads it
//! ([`crate::parse`]). Data hledger can't convert either refuses the report
//! as any syntax it refuses does ([`read_checks`]); data only this engine
//! won't read refuses it as unsupported.

use std::sync::Arc;

use crate::hledger_check::{Outcome, read_checks};
use crate::lots::config::NamedTypes;
use crate::model::{Journal, Tindex};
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
    let mut types: Option<NamedTypes> = None;
    let mut numbered: u32 = 0;
    for raw in files {
        refuse_unread_csv(raw)?;
        let mut file = crate::pipeline::with_time_entries(raw);
        if !aliases.is_empty() {
            rename_accounts(&mut file, &aliases)?;
        }
        // One file's come from its declarations ([`account_types`]).
        if files.len() > 1 {
            // Before the forecast and `=` rules, as hledger does: an account
            // only they post to isn't one this file finds a type for.
            let own = NamedTypes::of_one_file(&file.accounts, &file.transactions);
            match &mut types {
                None => types = Some(own),
                Some(so_far) => so_far.join(own),
            }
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
        if files.len() > 1 {
            crate::wire::settle_inherited_tags(&mut file);
        }
        joined = Some(match joined {
            None => file,
            Some(so_far) => join(so_far, file),
        });
    }
    let mut journal = joined
        .ok_or_else(|| CommandError::Invalid("a report needs at least one journal".to_string()))?;
    journal.joined_types = types.map(Arc::new);
    super::cost::convert_split_postings(&mut journal, options)?;
    if options.lots {
        crate::lots::expand_lot_detail(&mut journal);
    }
    Ok(journal)
}

/// CSV data included in the journal that hledger may read and the parser
/// didn't: its transactions are missing, so no report over the rest is right.
fn refuse_unread_csv(journal: &Journal) -> Result<(), CommandError> {
    journal.unread_data().map_or(Ok(()), |finding| {
        Err(CommandError::Unsupported(format!(
            "{}:{}: {}",
            finding.source_file.display(),
            finding.line,
            finding.message
        )))
    })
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

/// `later` added after `so_far`: its transactions (numbered as they were),
/// rules, declarations and prices. A commodity's style is the first file's
/// that has one. An account declared in both keeps its first place, with both
/// files' declarations. What describes one file (its name, its leading
/// comment, its `decimal-mark`) stays the first's.
///
/// Declarations are pooled: [`load`] settles what each file's give its own
/// postings before it joins them.
#[must_use]
pub fn join(mut so_far: Journal, later: Journal) -> Journal {
    // Destructured so a new `Journal` field is a compile error here rather
    // than a silently dropped one.
    let Journal {
        source_name: _,
        source_files,
        data_files,
        transactions,
        time_transactions,
        periodic_transactions,
        auto_rules,
        accounts,
        aliases,
        commodity_styles,
        commodity_tags,
        commodity_aliases,
        declared_commodities,
        assert_rules,
        findings,
        prices,
        default_commodity,
        decimal_mark: _,
        leading_comment: _,
        joined_types: _,
    } = later;
    so_far.source_files.extend(source_files);
    so_far.data_files.extend(data_files);
    so_far.transactions.extend(transactions);
    so_far.time_transactions.extend(time_transactions);
    so_far.periodic_transactions.extend(periodic_transactions);
    so_far.auto_rules.extend(auto_rules);
    for declaration in accounts {
        match so_far
            .accounts
            .iter_mut()
            .find(|first| first.name == declaration.name)
        {
            None => so_far.accounts.push(declaration),
            Some(first) => crate::parse::join_declarations(first, declaration),
        }
    }
    so_far.aliases.extend(aliases);
    for (commodity, style) in commodity_styles {
        if !so_far.commodity_styles.iter().any(|(c, _)| *c == commodity) {
            so_far.commodity_styles.push((commodity, style));
        }
    }
    so_far.commodity_tags.extend(commodity_tags);
    so_far.commodity_aliases.extend(commodity_aliases);
    for commodity in declared_commodities {
        if !so_far.declared_commodities.contains(&commodity) {
            so_far.declared_commodities.push(commodity);
        }
    }
    so_far.assert_rules.extend(assert_rules);
    so_far.findings.extend(findings);
    so_far.prices = crate::price_table::PriceTable::concat([&so_far.prices, &prices]);
    so_far.default_commodity = so_far.default_commodity.or(default_commodity);
    so_far
}

/// The journal's account types, by the rule every reader shares: an account's
/// declared type, else its nearest declared ancestor's, else the one its name
/// implies. A journal of several files has its own
/// ([`Journal::joined_types`]). hledger differs in one case on purpose: with
/// `assets:bank:checking` declared `type: C` it stops reading other names as
/// Cash, so `assets:bank:savings` is an Asset there unless `type: A` is
/// declared too (2.0.99, 2026-12-27).
pub(crate) fn account_types(journal: &Journal) -> Arc<NamedTypes> {
    journal
        .joined_types
        .clone()
        .unwrap_or_else(|| Arc::new(NamedTypes::of(&journal.accounts, &journal.transactions)))
}

/// hledger's `journalAccountForType`: the first account declared with type
/// `account_type`, else the first by name of that type in the account tree
/// (parents the journal only implies included: written
/// `equity:conversion:€-$` makes `equity:conversion` the first), else
/// `default`.
pub(crate) fn account_for_type(
    journal: &Journal,
    types: &NamedTypes,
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
