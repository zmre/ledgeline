//! `ledgeline bench` (hidden): time the native engine the way hledger's
//! PERFORMANCE.html times `hledger -f FILE balance|print|register|stats`.
//!
//! Pure engine, read-only. The journal is opened through the app's own load
//! path — [`JournalEditor::open`] (one read of every file, `include`s
//! confined to the journal's folder, ropes built) followed by hledger 2's lot
//! tracking ([`ledgeline_core::lots::apply_shared`]), exactly what a
//! [`crate::AppState`] snapshot starts from. Nothing else runs: no hledger
//! subprocess, no `hledger.conf` (so `=` rules are NOT applied, as hledger
//! without `--auto`), no preferences, no recents, no auto-prices, no sorting,
//! and no write of any kind.
//!
//! Every report is formatted into a [`BufWriter`] so the formatting cost is
//! paid, as hledger pays it, even when stdout is `/dev/null`.
//!
//! # Timing modes
//!
//! * default — one load + one report, output to stdout (a cold process run).
//! * `--repeat N` — load + report N times in-process; per-iteration timings
//!   and min/median on stderr.
//! * `--warm` — load once, then time only the report step N times (`--repeat`
//!   still sets N): the analogue of hledger's in-process repl rows.
//!
//! In both repeating modes the first iteration writes to stdout and the rest
//! format into a buffered sink, so stdout carries exactly one report.

use clap::{Args, ValueEnum};
use ledgeline_core::assertions::posting_order;
use ledgeline_core::display::{format_amount, write_amount};
use ledgeline_core::journal_meta::report_styles;
use ledgeline_core::model::{AmountStyle, Commodity, Journal};
use ledgeline_core::reports::{MixedAmount, PostingFilter, account_totals};
use ledgeline_core::view::wire::default_style;
use ledgeline_core::{Dec, DecError, EditError, JournalEditor, format_transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which hledger-equivalent report to produce.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchReport {
    /// Flat per-account balances plus a total (`hledger balance`).
    Balance,
    /// Every transaction re-rendered in date order (`hledger print`).
    Print,
    /// One line per posting with a running total (`hledger register`).
    Register,
    /// Journal counts and load throughput (`hledger stats`).
    Stats,
}

/// Arguments of the hidden `ledgeline bench` subcommand.
#[derive(Args, Debug, Clone)]
pub struct CliBench {
    /// The report to time.
    #[arg(value_enum)]
    report: BenchReport,

    /// The journal to load. Its `include`d files are loaded with it.
    journal: PathBuf,

    /// balance only: print `"account","balance"` CSV, one row per commodity,
    /// for diffing against `hledger balance --flat -O csv`.
    #[arg(long)]
    csv: bool,

    /// Run N times in-process and report per-iteration timings on stderr.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
    repeat: u32,

    /// Load once and time only the report step (`--repeat` times).
    #[arg(long)]
    warm: bool,
}

/// Why a bench run failed.
#[derive(Debug, thiserror::Error)]
pub enum BenchError {
    /// The journal could not be read or parsed.
    #[error("loading {path}: {source}")]
    Load { path: String, source: EditError },
    /// Decimal overflow while summing.
    #[error("summing: {0}")]
    Decimal(#[from] DecError),
    /// Writing the report failed.
    #[error("writing output: {0}")]
    Io(#[from] io::Error),
    /// `--csv` was given to a report other than `balance`.
    #[error("--csv applies to `bench balance` only")]
    CsvNotBalance,
}

/// The two journals a report reads: `raw` as the files spell it (what
/// `print` renders) and `journal` with lot tracking applied (what every other
/// report reads, as the app's snapshot does).
struct Loaded {
    raw: Arc<Journal>,
    journal: Arc<Journal>,
}

/// Open `path` through the app's load path. Read-only.
fn load(path: &Path) -> Result<Loaded, BenchError> {
    let editor = JournalEditor::open(path).map_err(|source| BenchError::Load {
        path: path.display().to_string(),
        source,
    })?;
    let raw = Arc::clone(editor.journal());
    let journal = ledgeline_core::lots::apply_shared(&raw);
    Ok(Loaded { raw, journal })
}

/// Run `ledgeline bench`.
///
/// # Errors
/// The [`BenchError`] as a sentence for `main` to print.
pub fn run_cli_bench(args: &CliBench) -> Result<(), String> {
    run(args).map_err(|error| error.to_string())
}

fn run(args: &CliBench) -> Result<(), BenchError> {
    if args.csv && args.report != BenchReport::Balance {
        return Err(BenchError::CsvNotBalance);
    }
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if args.warm {
        run_warm(args, &mut out)?;
    } else if args.repeat > 1 {
        run_repeated(args, &mut out)?;
    } else {
        let started = Instant::now();
        let loaded = load(&args.journal)?;
        render(args, &loaded, started.elapsed(), &mut out)?;
    }
    out.flush()?;
    Ok(())
}

/// `--repeat N`: load + report N times.
fn run_repeated(args: &CliBench, out: &mut impl Write) -> Result<(), BenchError> {
    let mut totals = Vec::with_capacity(args.repeat as usize);
    for iteration in 0..args.repeat {
        let started = Instant::now();
        let loaded = load(&args.journal)?;
        let load_time = started.elapsed();
        render_iteration(args, &loaded, load_time, iteration, out)?;
        let total = started.elapsed();
        eprintln!(
            "iter {:>3}: load {:>9.3} ms  report {:>9.3} ms  total {:>9.3} ms",
            iteration + 1,
            ms(load_time),
            ms(total.saturating_sub(load_time)),
            ms(total),
        );
        totals.push(total);
    }
    eprintln!("load+report: {}", summary(&mut totals));
    Ok(())
}

/// `--warm`: load once, time the report step N times.
fn run_warm(args: &CliBench, out: &mut impl Write) -> Result<(), BenchError> {
    let started = Instant::now();
    let loaded = load(&args.journal)?;
    let load_time = started.elapsed();
    eprintln!("load: {:.3} ms (once)", ms(load_time));
    let mut reports = Vec::with_capacity(args.repeat as usize);
    for iteration in 0..args.repeat {
        let started = Instant::now();
        render_iteration(args, &loaded, load_time, iteration, out)?;
        let elapsed = started.elapsed();
        eprintln!("iter {:>3}: report {:>9.3} ms", iteration + 1, ms(elapsed));
        reports.push(elapsed);
    }
    eprintln!("report (warm): {}", summary(&mut reports));
    Ok(())
}

/// The first iteration writes to `out`; later ones format into a buffered
/// sink so the formatting cost stays in the timing but stdout holds one copy.
fn render_iteration(
    args: &CliBench,
    loaded: &Loaded,
    load_time: Duration,
    iteration: u32,
    out: &mut impl Write,
) -> Result<(), BenchError> {
    if iteration == 0 {
        render(args, loaded, load_time, out)
    } else {
        let mut sink = BufWriter::new(io::sink());
        render(args, loaded, load_time, &mut sink)?;
        sink.flush()?;
        Ok(())
    }
}

fn render(
    args: &CliBench,
    loaded: &Loaded,
    load_time: Duration,
    out: &mut impl Write,
) -> Result<(), BenchError> {
    match args.report {
        BenchReport::Balance if args.csv => balance_csv(&loaded.journal, out),
        BenchReport::Balance => balance(&loaded.journal, out),
        BenchReport::Print => print(&loaded.raw, out),
        BenchReport::Register => register(&loaded.journal, out),
        BenchReport::Stats => stats(&loaded.journal, &args.journal, load_time, out),
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// `min X ms, median Y ms (N runs)`; sorts `samples`.
fn summary(samples: &mut [Duration]) -> String {
    samples.sort_unstable();
    let min = samples.first().copied().unwrap_or_default();
    let median = samples.get(samples.len() / 2).copied().unwrap_or_default();
    format!(
        "min {:.3} ms, median {:.3} ms ({} runs)",
        ms(min),
        ms(median),
        samples.len()
    )
}

/// Display styles for aggregated amounts, hledger's way
/// ([`report_styles`]: first-seen style, precision raised to the widest).
struct Styles {
    by_commodity: BTreeMap<Commodity, AmountStyle>,
    fallback: AmountStyle,
}

impl Styles {
    fn of(journal: &Journal) -> Self {
        Self {
            by_commodity: report_styles(journal),
            fallback: default_style(),
        }
    }

    /// [`Self::of`] without digit grouping: hledger's `-O csv` writes
    /// `$27668.81`, not `$27,668.81`.
    fn ungrouped(journal: &Journal) -> Self {
        let mut styles = Self::of(journal);
        for style in styles
            .by_commodity
            .values_mut()
            .chain(std::iter::once(&mut styles.fallback))
        {
            style.digit_groups = None;
        }
        styles
    }

    fn style(&self, commodity: &Commodity) -> &AmountStyle {
        self.by_commodity.get(commodity).unwrap_or(&self.fallback)
    }

    /// One amount at its commodity's full display precision (no cap).
    fn amount(&self, commodity: &Commodity, qty: Dec) -> String {
        format_amount(commodity.as_str(), qty, self.style(commodity), u32::MAX)
    }

    /// [`Self::amount`] appended to `out`.
    fn write_amount(&self, out: &mut String, commodity: &Commodity, qty: Dec) {
        write_amount(
            out,
            commodity.as_str(),
            qty,
            self.style(commodity),
            u32::MAX,
        );
    }

    /// A mixed amount's non-zero parts joined by `, `; `0` when none.
    fn mixed(&self, amount: &MixedAmount) -> String {
        let mut out = String::new();
        self.write_mixed(&mut out, amount);
        out
    }

    /// [`Self::mixed`] appended to `out`.
    fn write_mixed(&self, out: &mut String, amount: &MixedAmount) {
        let start = out.len();
        for (commodity, qty) in amount.iter().filter(|(_, qty)| !qty.is_zero()) {
            if out.len() > start {
                out.push_str(", ");
            }
            self.write_amount(out, commodity, *qty);
        }
        if out.len() == start {
            out.push('0');
        }
    }
}

/// Per-account totals as written (no cost conversion, no valuation) and
/// their grand total — `hledger balance --flat`.
fn balances(journal: &Journal) -> Result<(BTreeMap<String, MixedAmount>, MixedAmount), DecError> {
    let totals = account_totals(&journal.transactions, &PostingFilter::default())?;
    let mut grand = MixedAmount::new();
    for amount in totals.values() {
        grand.ma_add_assign(amount)?;
    }
    Ok((totals, grand))
}

fn balance(journal: &Journal, out: &mut impl Write) -> Result<(), BenchError> {
    let styles = Styles::of(journal);
    let (totals, grand) = balances(journal)?;
    for (account, amount) in totals.iter().filter(|(_, amount)| !amount.is_zero()) {
        writeln!(out, "{:>20}  {account}", styles.mixed(amount))?;
    }
    writeln!(out, "--------------------")?;
    writeln!(out, "{:>20}", styles.mixed(&grand))?;
    Ok(())
}

/// `"account","balance"`, one row per commodity, accounts in name order, then
/// the `"Total:"` rows. A zero total is one `"Total:","0"` row, as hledger
/// writes it.
fn balance_csv(journal: &Journal, out: &mut impl Write) -> Result<(), BenchError> {
    let styles = Styles::ungrouped(journal);
    let (totals, grand) = balances(journal)?;
    writeln!(out, "\"account\",\"balance\"")?;
    for (account, amount) in &totals {
        for (commodity, qty) in amount.iter().filter(|(_, qty)| !qty.is_zero()) {
            csv_row(out, account, &styles.amount(commodity, *qty))?;
        }
    }
    let mut total_rows = grand.iter().filter(|(_, qty)| !qty.is_zero()).peekable();
    if total_rows.peek().is_none() {
        csv_row(out, "Total:", "0")?;
    }
    for (commodity, qty) in total_rows {
        csv_row(out, "Total:", &styles.amount(commodity, *qty))?;
    }
    Ok(())
}

fn csv_row(out: &mut impl Write, account: &str, amount: &str) -> io::Result<()> {
    writeln!(
        out,
        "\"{}\",\"{}\"",
        csv_escape(account),
        csv_escape(amount)
    )
}

fn csv_escape(field: &str) -> std::borrow::Cow<'_, str> {
    if field.contains('"') {
        std::borrow::Cow::Owned(field.replace('"', "\"\""))
    } else {
        std::borrow::Cow::Borrowed(field)
    }
}

/// Every transaction as the files spell it, in date order with ties in file
/// order (hledger print's order).
fn print(raw: &Journal, out: &mut impl Write) -> Result<(), BenchError> {
    let mut order: Vec<&ledgeline_core::model::Transaction> = raw.transactions.iter().collect();
    order.sort_by(|a, b| a.date.cmp(&b.date));
    for txn in order {
        out.write_all(format_transaction(txn).as_bytes())?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// One line per posting in posting-date order: date, description, account,
/// amount, running total of every posting so far (`hledger register`).
///
/// The running total is a [`RunningTotal`]: only the commodity a posting moved
/// is rendered again, and every line is assembled in one reused buffer.
fn register(journal: &Journal, out: &mut impl Write) -> Result<(), BenchError> {
    let styles = Styles::of(journal);
    let mut running = RunningTotal::default();
    let mut change = String::new();
    let mut line = String::new();
    for at in posting_order(journal) {
        let (txn, posting) = at.resolve(journal);
        change.clear();
        match posting.amounts.as_slice() {
            // Nearly every posting: one amount, rendered as `mixed` would.
            [amount] if amount.quantity.is_zero() => change.push('0'),
            [amount] => styles.write_amount(&mut change, &amount.commodity, amount.quantity),
            amounts => {
                let mut sum = MixedAmount::new();
                for amount in amounts {
                    sum.accumulate(&amount.commodity, amount.quantity)?;
                }
                styles.write_mixed(&mut change, &sum);
            }
        }
        for amount in &posting.amounts {
            running.add(&styles, &amount.commodity, amount.quantity)?;
        }
        line.clear();
        // `fmt::Write` into a `String` cannot fail.
        let _ = writeln!(
            line,
            "{} {:<30} {:<30} {:>14} {:>14}",
            at.date(journal),
            txn.description,
            posting.account.0,
            change,
            running.shown(),
        );
        out.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// One commodity of a [`RunningTotal`].
struct Slot<'j> {
    commodity: &'j Commodity,
    qty: Dec,
    /// `qty` rendered; empty while `qty` is zero (a zero part is not shown).
    shown: String,
}

/// `hledger register`'s running total, kept rendered between rows.
///
/// Rendering every commodity on every row was three quarters of a register
/// over hledger's benchmark journal, where a row moves one commodity and the
/// total shows 26. Each commodity's rendering is kept and only the one a
/// posting moved is rendered again; the total is joined from the kept parts.
///
/// Byte-identical to `Styles::mixed` over a `MixedAmount` accumulated the
/// same way: the slots are in the same (lexical) order, each quantity is the
/// same sequence of [`Dec::add`]s (first amount kept as written), and zero
/// parts are left out, `0` when none is left.
#[derive(Default)]
struct RunningTotal<'j> {
    /// Sorted by commodity, as `MixedAmount` iterates.
    slots: Vec<Slot<'j>>,
    /// The total as last rendered.
    shown: String,
    /// A slot changed since `shown` was rendered (empty `shown`: never
    /// rendered).
    stale: bool,
}

impl<'j> RunningTotal<'j> {
    /// Add `qty` of `commodity` and render that commodity again.
    fn add(&mut self, styles: &Styles, commodity: &'j Commodity, qty: Dec) -> Result<(), DecError> {
        let slot = match self
            .slots
            .binary_search_by(|slot| slot.commodity.cmp(commodity))
        {
            Ok(at) => {
                let slot = &mut self.slots[at];
                slot.qty = slot.qty.add(qty)?;
                slot
            }
            Err(at) => {
                self.slots.insert(
                    at,
                    Slot {
                        commodity,
                        qty,
                        shown: String::new(),
                    },
                );
                &mut self.slots[at]
            }
        };
        slot.shown.clear();
        if !slot.qty.is_zero() {
            styles.write_amount(&mut slot.shown, commodity, slot.qty);
        }
        self.stale = true;
        Ok(())
    }

    /// The non-zero parts joined by `, `; `0` when none.
    fn shown(&mut self) -> &str {
        // Empty only before the first `add`: never rendered yet.
        if self.stale || self.shown.is_empty() {
            self.shown.clear();
            for part in self.slots.iter().map(|slot| &slot.shown) {
                if part.is_empty() {
                    continue;
                }
                if !self.shown.is_empty() {
                    self.shown.push_str(", ");
                }
                self.shown.push_str(part);
            }
            if self.shown.is_empty() {
                self.shown.push('0');
            }
            self.stale = false;
        }
        &self.shown
    }
}

/// The counts `hledger stats` reports, plus this engine's load time.
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    transactions: usize,
    postings: usize,
    accounts: usize,
    commodities: usize,
    prices: usize,
    first: Option<String>,
    last: Option<String>,
}

impl Counts {
    /// Accounts: every posted or declared account. Commodities: every one an
    /// amount or a cost is written in.
    fn of(journal: &Journal) -> Self {
        let postings = || journal.transactions.iter().flat_map(|t| &t.postings);
        let accounts: BTreeSet<&str> = postings()
            .map(|p| p.account.as_str())
            .chain(journal.accounts.iter().map(|a| a.name.as_str()))
            .collect();
        let commodities: BTreeSet<&Commodity> = postings()
            .flat_map(|p| &p.amounts)
            .flat_map(|a| {
                std::iter::once(&a.commodity).chain(a.cost.as_deref().map(|c| &c.amount.commodity))
            })
            .collect();
        let dates = journal.transactions.iter().map(|t| t.date.as_str());
        Self {
            transactions: journal.transactions.len(),
            postings: postings().count(),
            accounts: accounts.len(),
            commodities: commodities.len(),
            prices: journal.prices.len(),
            first: dates.clone().min().map(str::to_string),
            last: dates.max().map(str::to_string),
        }
    }
}

fn stats(
    journal: &Journal,
    path: &Path,
    load_time: Duration,
    out: &mut impl Write,
) -> Result<(), BenchError> {
    let counts = Counts::of(journal);
    let seconds = load_time.as_secs_f64();
    #[allow(clippy::cast_precision_loss)] // a transaction count fits an f64 exactly
    let rate = if seconds > 0.0 {
        counts.transactions as f64 / seconds
    } else {
        0.0
    };
    writeln!(out, "Main file           : {}", path.display())?;
    writeln!(
        out,
        "Included files      : {}",
        journal.source_files.len().saturating_sub(1)
    )?;
    writeln!(
        out,
        "Txns span           : {} to {}",
        counts.first.as_deref().unwrap_or("-"),
        counts.last.as_deref().unwrap_or("-")
    )?;
    writeln!(out, "Txns                : {}", counts.transactions)?;
    writeln!(out, "Postings            : {}", counts.postings)?;
    writeln!(out, "Accounts            : {}", counts.accounts)?;
    writeln!(out, "Commodities         : {}", counts.commodities)?;
    writeln!(out, "Market prices       : {}", counts.prices)?;
    writeln!(
        out,
        "Load time           : {:.3} s elapsed, {rate:.0} txns/s",
        seconds
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Loaded {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sample.journal");
        load(&path).expect("sample journal loads")
    }

    fn rendered(f: impl FnOnce(&mut Vec<u8>) -> Result<(), BenchError>) -> String {
        let mut out = Vec::new();
        f(&mut out).expect("report renders");
        String::from_utf8(out).expect("utf-8")
    }

    /// A journal of plain transfers (no costs) nets to zero in every
    /// commodity, and the CSV says so with one `"Total:","0"` row.
    #[test]
    fn bench_balance_of_plain_transfers_totals_zero() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("t.journal");
        std::fs::write(
            &path,
            "2026-01-01 a\n  x:1  1 A\n  y\n\n2026-01-02 b\n  y  2.50 B\n  x:2  -2.50 B\n",
        )
        .expect("write");
        let loaded = load(&path).expect("loads");
        let (totals, grand) = balances(&loaded.journal).expect("sums");
        assert!(grand.is_zero());
        assert_eq!(totals.len(), 3);
        let csv = rendered(|out| balance_csv(&loaded.journal, out));
        assert_eq!(
            csv,
            "\"account\",\"balance\"\n\"x:1\",\"1 A\"\n\"x:2\",\"-2.50 B\"\n\
             \"y\",\"-1 A\"\n\"y\",\"2.50 B\"\n\"Total:\",\"0\"\n"
        );
    }

    /// The balance total is the sum of the account rows, and the sample's
    /// dollar total matches `hledger -f fixtures/sample.journal bal --flat`.
    #[test]
    fn bench_balance_total_is_sum_of_accounts() {
        let loaded = sample();
        let (totals, grand) = balances(&loaded.journal).expect("sums");
        let resummed = totals
            .values()
            .try_fold(MixedAmount::new(), |acc, amount| acc.ma_add(amount))
            .expect("sums");
        assert_eq!(resummed, grand);
        let csv = rendered(|out| balance_csv(&loaded.journal, out));
        assert!(csv.contains("\"Total:\",\"$-430677.50\""));
        assert!(csv.contains("\"Total:\",\"1500,00 EUR\""));
    }

    #[test]
    fn bench_register_has_one_line_per_posting() {
        let loaded = sample();
        let postings: usize = loaded
            .journal
            .transactions
            .iter()
            .map(|t| t.postings.len())
            .sum();
        let text = rendered(|out| register(&loaded.journal, out));
        assert_eq!(text.lines().count(), postings);
    }

    #[test]
    fn bench_stats_counts_match_the_journal() {
        let loaded = sample();
        let counts = Counts::of(&loaded.journal);
        assert_eq!(counts.transactions, loaded.journal.transactions.len());
        assert_eq!(counts.prices, loaded.journal.prices.len());
        assert!(counts.postings >= 2 * counts.transactions);
        assert!(
            counts.commodities >= 7,
            "sample posts $, EUR and five stocks"
        );
        let text = rendered(|out| stats(&loaded.journal, Path::new("s"), Duration::ZERO, out));
        assert!(text.contains(&format!("Txns                : {}", counts.transactions)));
    }

    #[test]
    fn bench_print_renders_every_transaction() {
        let loaded = sample();
        let text = rendered(|out| print(&loaded.raw, out));
        let reparsed =
            ledgeline_core::parse_journal(&text, "printed.journal").expect("print output parses");
        assert_eq!(reparsed.transactions.len(), loaded.raw.transactions.len());
    }
}
