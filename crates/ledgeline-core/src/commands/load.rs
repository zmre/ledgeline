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

use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::hledger_check::{Outcome, read_checks};
use crate::lots::config::NamedTypes;
use crate::model::{Journal, Tindex, Transaction};
use crate::parse::CliAliases;
use crate::report_options::{CostMode, Forecast, ReportOptions};
use crate::reports::periods::add_days;

use super::{Answer, CommandError};

/// How far ahead `--forecast` with no end looks, in days from today:
/// hledger's default (2.0.99 forecasts through today + 179 days).
const FORECAST_DAYS: i64 = 180;

/// What [`load`] reads of a report's options: two reports with equal ones
/// read one and the same journal, so [`Loads`] shares it between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOptions {
    /// `--alias` values, in order.
    aliases: Vec<String>,
    /// `--auto`.
    auto: bool,
    /// `--forecast`, with what its days depend on.
    forecast: Option<ForecastDays>,
    /// `--infer-costs`.
    infer_costs: bool,
    /// `--infer-equity`, where it adds postings: not with `-B`.
    infer_equity: bool,
    /// `-B` over lots kept collapsed: split lot postings converted to cost.
    split_at_cost: bool,
    /// `--lots`.
    lots: bool,
    /// Today: what an `assert` directive tests its accounts as of.
    today: String,
}

/// `--forecast`, and the report's own dates, which bound it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ForecastDays {
    forecast: Forecast,
    begin: Option<String>,
    end: Option<String>,
}

impl LoadOptions {
    /// What `options` asks of [`load`].
    #[must_use]
    pub fn of(options: &ReportOptions) -> Self {
        let at_cost = options.cost == Some(CostMode::Cost);
        Self {
            aliases: options.aliases.clone(),
            auto: options.auto,
            forecast: options.forecast.clone().map(|forecast| ForecastDays {
                forecast,
                begin: options.begin.clone(),
                end: options.end.clone(),
            }),
            infer_costs: options.infer_costs,
            infer_equity: options.infer_equity && !at_cost,
            split_at_cost: at_cost && !options.lots,
            lots: options.lots,
            today: options.today.clone(),
        }
    }

    /// These without what `files` have nothing for (`--auto` with no `=`
    /// rules, `--forecast` with no `~` rules, `-B` with no lots), so such a
    /// report shares the plain one's journal.
    fn over(mut self, files: &[&Journal]) -> Self {
        self.auto &= files.iter().any(|file| !file.auto_rules.is_empty());
        self.forecast = self.forecast.filter(|_| {
            files
                .iter()
                .any(|file| !file.periodic_transactions.is_empty())
        });
        self.split_at_cost &= files.iter().any(|file| crate::lots::uses_lots(file));
        self
    }
}

/// The journal a report over `files` reads (each file as the parser read it,
/// on its own, in `-f` order), with the options' `--alias`, `--auto` and
/// `--forecast` applied. One file nothing changes is borrowed as it is.
///
/// # Errors
/// [`CommandError::Invalid`] where hledger refuses the journal or an option;
/// [`CommandError::Unsupported`] for a construct this engine can't read yet.
pub fn load<'a>(
    files: &[&'a Journal],
    options: &LoadOptions,
) -> Result<Cow<'a, Journal>, CommandError> {
    let aliases = CliAliases::parse(&options.aliases).map_err(CommandError::Invalid)?;
    let mut joined: Option<Cow<'a, Journal>> = None;
    let mut types: Option<NamedTypes> = None;
    let mut numbered: u32 = 0;
    for raw in files {
        refuse_unread_csv(raw)?;
        let mut file = crate::pipeline::with_time_entries(raw);
        if !aliases.is_empty() {
            rename_accounts(file.to_mut(), &aliases)?;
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
        if let Some(days) = &options.forecast {
            let generated = forecast(&file, days, &options.today)?;
            if !generated.is_empty() {
                file.to_mut().transactions.extend(generated);
            }
        }
        let mut file = crate::pipeline::processed_cow(file, options.auto, options.infer_costs);
        match read_checks(&file, &options.today) {
            Outcome::Pass => {}
            Outcome::Fail(problem) => return Err(CommandError::Invalid(problem.to_string())),
            Outcome::Unchecked(why) => return Err(CommandError::Unsupported(why)),
        }
        if options.infer_equity {
            super::equity::add_conversion_postings(file.to_mut())?;
        }
        number(&mut file, &mut numbered);
        if files.len() > 1 {
            crate::wire::settle_inherited_tags(file.to_mut());
        }
        joined = Some(match joined {
            None => file,
            Some(so_far) => Cow::Owned(join(so_far.into_owned(), file.into_owned())),
        });
    }
    let mut journal = joined
        .ok_or_else(|| CommandError::Invalid("a report needs at least one journal".to_string()))?;
    if let Some(types) = types {
        journal.to_mut().joined_types = Some(Arc::new(types));
    }
    if options.split_at_cost && crate::lots::uses_lots(&journal) {
        super::cost::convert_split_postings(journal.to_mut())?;
    }
    if options.lots {
        crate::lots::expand_lot_detail(journal.to_mut());
    }
    Ok(journal)
}

/// `file`'s transactions numbered on from `numbered`, as they usually are
/// already.
fn number(file: &mut Cow<'_, Journal>, numbered: &mut u32) {
    let first = *numbered + 1;
    let numbers = || (first..).map(Tindex);
    if !file
        .transactions
        .iter()
        .map(|txn| txn.index)
        .eq(numbers().take(file.transactions.len()))
    {
        for (txn, index) in file.to_mut().transactions.iter_mut().zip(numbers()) {
            txn.index = index;
        }
    }
    *numbered += u32::try_from(file.transactions.len()).unwrap_or(u32::MAX - *numbered);
}

/// One journal per [`LoadOptions`], or `None` where that is the one file as
/// the parser read it.
type Loaded = OnceLock<Result<Option<Journal>, CommandError>>;

/// The journals the reports over one set of files read, each read once and
/// shared by every report with the same [`LoadOptions`]: a page of twenty
/// reports then reads the books once, not twenty times.
///
/// It belongs to its files: make a new one when they change.
#[derive(Debug, Default)]
pub struct Loads {
    /// Least recently used first.
    kept: Mutex<Vec<(LoadOptions, Arc<Loaded>)>>,
}

impl Loads {
    /// The most journals kept: each may be a copy of the whole books, and
    /// reports of one page rarely read them in more ways than this.
    const MOST: usize = 4;

    /// As [`super::run`] over `files`, always the same ones.
    ///
    /// # Errors
    /// As [`super::run`].
    pub fn run(&self, files: &[&Journal], options: &ReportOptions) -> Result<Answer, CommandError> {
        super::supports(options)?;
        let wanted = LoadOptions::of(options).over(files);
        let slot = self.slot(&wanted);
        // Asked for by several blocks at once, it is read once.
        let loaded = slot
            .get_or_init(|| {
                load(files, &wanted).map(|journal| match journal {
                    Cow::Borrowed(_) => None,
                    Cow::Owned(journal) => Some(journal),
                })
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let journal = match (loaded, files) {
            (Some(journal), _) => journal,
            (None, [only]) => only,
            // `load` joins several files into a journal of its own.
            (None, _) => return super::run(files, options),
        };
        super::answer(journal, options)
    }

    fn slot(&self, wanted: &LoadOptions) -> Arc<Loaded> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = match kept.iter().position(|(options, _)| options == wanted) {
            Some(at) => kept.remove(at),
            None => (wanted.clone(), Arc::default()),
        };
        let slot = Arc::clone(&entry.1);
        kept.push(entry);
        if kept.len() > Self::MOST {
            kept.remove(0);
        }
        slot
    }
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
fn forecast_span(file: &Journal, days: &ForecastDays, today: &str) -> (String, String) {
    let ForecastDays {
        forecast,
        begin,
        end,
    } = days;
    let after_last = file
        .transactions
        .iter()
        .flat_map(|txn| {
            std::iter::once(txn.date.as_str())
                .chain(txn.postings.iter().filter_map(|p| p.date.as_deref()))
        })
        .max()
        .map(|last| add_days(last, 1));
    let begin = match (&forecast.begin, after_last, begin) {
        (Some(begin), _, _) => begin.clone(),
        (None, Some(after_last), Some(report)) => after_last.max(report.clone()),
        (None, Some(after_last), None) => after_last,
        (None, None, Some(report)) => report.clone(),
        (None, None, None) => today.to_string(),
    };
    let end = forecast
        .end
        .clone()
        .or_else(|| end.clone())
        .unwrap_or_else(|| add_days(today, FORECAST_DAYS));
    (begin, end)
}

/// The transactions `file`'s `~` rules forecast.
fn forecast(
    file: &Journal,
    days: &ForecastDays,
    today: &str,
) -> Result<Vec<Transaction>, CommandError> {
    if file.periodic_transactions.is_empty() {
        return Ok(Vec::new());
    }
    let (begin, end) = forecast_span(file, days, today);
    if begin >= end {
        return Ok(Vec::new());
    }
    crate::reports::budget::forecast_rule_transactions(file, &begin, &add_days(&end, -1))
        .map_err(|error| CommandError::Invalid(error.to_string()))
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

/// [`account_types`], read when first asked for: most queries never do, and
/// it is a pass over every posting.
pub(crate) struct LazyTypes<'j> {
    journal: &'j Journal,
    types: OnceLock<Arc<NamedTypes>>,
}

impl<'j> LazyTypes<'j> {
    pub(crate) fn of(journal: &'j Journal) -> Self {
        Self {
            journal,
            types: OnceLock::new(),
        }
    }

    /// The type of `account`.
    pub(crate) fn account_type(&self, account: &str) -> Option<crate::lots::config::AcctType> {
        self.types
            .get_or_init(|| account_types(self.journal))
            .account_type(account)
    }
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
