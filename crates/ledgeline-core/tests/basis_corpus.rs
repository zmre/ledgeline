//! hledger 2 cost-basis parity (plan 55, "Basis parity, 2026-12-05").
//!
//! `fixtures/corpus/hledger2/basis/` holds the cases of hledger 2.0's own
//! `holdings.test` and `journal/gain.test`, each with its input journal
//! (copied under hledger's GPL-3.0-or-later licence, provenance header on
//! each) and hledger 2.0's `-O json` output for the case's ACTUAL command —
//! its `-e`/`-b`/`-p` dates, `--lots`, `-X`, queries, report intervals,
//! `--change`/`--cumulative` — captured by `scripts/gen-basis-corpus.sh`.
//! A single-date `holdings` case also carries the same command with `-E`
//! (`output_e`), because hledger's JSON has no totals row and only `-E`
//! shows the realised gain of a closed position.
//!
//! Like is compared with like. hledger's `holdings` rows are per account (or
//! per lot, with `--lots`); Ledgeline's Holdings page is per symbol. So:
//!
//! - each **row** is held to the lots Ledgeline holds in that account
//!   ([`held_lots`], what `/api/holdings/lots` serves): units, total cost,
//!   unit/avg cost, realised gain ([`realised_gains`]), and — valued at the
//!   price the Holdings page found for the symbol — unit price, value,
//!   unrealised gain and its percent, and weight;
//! - each **commodity's** rows, summed, are held to the page's [`Holding`]
//!   ([`compute_holdings`]): shares, basis, average cost, market value, gain
//!   and Gain % (a windowed gain under `-b`);
//! - each **period** of an interval report is held to the page's totals on
//!   that date.
//!
//! XIRR is never compared: Ledgeline computes no XIRR (its returns are
//! simple Gain % and the chart's time-weighted return).
//!
//! Two differences are systematic and intentional, so they are counted, not
//! failed:
//! - **Price fallback.** With no `P` price, the Holdings page values a
//!   holding at its latest transaction price (hledger's
//!   `--infer-market-prices`); hledger leaves it unvalued. Where hledger has
//!   no value and Ledgeline's price came from a cost, the value columns are
//!   not compared (and are, under `--infer-market-prices`).
//! - **XIRR**, above.
//!
//! Everything else that differs is listed in [`DIVERGENCES`] with the reason,
//! and the test asserts each still differs. Cases whose subject is
//! presentation are listed in [`SKIPPED`].

mod common;

use ledgeline_core::decimal::Dec;
use ledgeline_core::holdings::{
    Holding, HoldingsReport, HoldingsScope, PriceSource, ReturnIncome, ScopeMode, compute_holdings,
};
use ledgeline_core::lots::holdings::{HeldLot, held_lots, realised_gains};
use ledgeline_core::model::{Commodity, Journal};
use ledgeline_core::reports::periods::add_days;
use ledgeline_core::reports::{PostingFilter, account_totals};
use ledgeline_core::{lots, parse_journal};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Cases whose subject is presentation, or that cannot be expressed in
/// Ledgeline: case id → why. The numbers they show are compared by another
/// case, named in the reason.
const SKIPPED: &[(&str, &str)] = &[
    (
        "gain-05",
        "`--value=DATE` values at a fixed date other than the report date; the Holdings page \
         always prices at its as-of date",
    ),
    ("gain-06", "`--value=DATE`, as gain-05"),
    (
        "gain-07",
        "balance-sheet layout of gain-03's historical gains (same numbers)",
    ),
    (
        "gain-08",
        "bare `@`, no lots: held by `bare_cost_basis_is_average_cost_and_realised_closes_the_gap` below",
    ),
    ("gain-09", "as gain-08, fully disposed"),
    (
        "holdings-41",
        "`--pivot cur:acct` regroups rows by commodity; holdings-40 shows the same numbers",
    ),
    (
        "holdings-60",
        "tree mode with `--lots --depth 1` (display of clipped rows); holdings-59 has the numbers",
    ),
    (
        "holdings-85",
        "relative report dates (`--today`, `-b lastweek`); holdings-82 pins the same one-day gain",
    ),
    (
        "holdings-86",
        "relative report dates (`--today`, `-Q` to today); holdings-84 pins the same totals",
    ),
];

/// The page's basis is converted into the valuation commodity on each
/// acquisition's date; hledger converts it at the report date.
const COST_CONVERTED_THEN: &str = "intentional: the Holdings page converts a cost in another \
     commodity at the acquisition date's rate (what was actually paid, in the base) and keeps \
     it; hledger converts the cost at the report date's rate, so its cost moves with the \
     exchange rate";

/// The page knows money by its symbol.
const CURRENCY_BY_SYMBOL: &str = "intentional heuristic: the Holdings page treats a commodity \
     as money only when it is a currency glyph or an ISO code the journal uses as money; any \
     other balance held outside equity/income/expenses is a security. hledger's `holdings` \
     lists only lot-tracked commodities";

/// The price fallback, at a gain window's start.
const PRICE_FALLBACK_AT_START: &str = "intentional: with no `P` price yet, the Holdings page \
     values a holding at its latest transaction price (hledger's `--infer-market-prices`), so \
     a window starting before the first `P` price still has a starting value and a gain; \
     hledger has none";

/// Known differences from hledger 2: case id → why. Each must still differ.
const DIVERGENCES: &[(&str, &str)] = &[
    ("gain-01", COST_CONVERTED_THEN),
    ("gain-02", COST_CONVERTED_THEN),
    ("gain-03", COST_CONVERTED_THEN),
    ("gain-04", COST_CONVERTED_THEN),
    (
        "holdings-15",
        "intentional (as gain-01): the page converts a $ cost into € at the acquisition date; \
         this journal has no $→€ rate until the report date, so the page's € basis is unknown \
         (it says so in a warning) where hledger converts the $500 at the report date's rate",
    ),
    (
        "holdings-39",
        "intentional: the Holdings page values every holding in ONE commodity (its base, $ \
         here), so the € lot's 10 AAPL are worth $720 and the row has no € value; hledger \
         values each lot in its own cost commodity ($720 and €600). Costs, units and realised \
         gains agree",
    ),
    ("holdings-40", "as holdings-39, rows clipped to depth 1"),
    (
        "holdings-47",
        "intentional: `lots: NONE` turns lot tracking off for assets:ira; the Holdings page \
         still counts what it holds (10 AAA at $10, so 20 AAA and $200), where hledger's \
         `holdings` leaves the account out",
    ),
    (
        "holdings-51",
        "hledger quirk, not copied (like lots-19): `holdings` reads a lot's cost back out of \
         its name, `{2026-01-01, $33.33333333}`, so with --round=none its total cost is \
         2 × $33.33333333 = $66.66666666; Ledgeline uses the lot's exact basis, $100 × 2/3 = \
         $66.666666666…; at display precision both are $66.67",
    ),
    ("holdings-54", CURRENCY_BY_SYMBOL),
    ("holdings-55", CURRENCY_BY_SYMBOL),
    ("holdings-91", PRICE_FALLBACK_AT_START),
    (
        "holdings-94",
        "intentional: the price fallback. BBB, bought at $4, has no `P` price until \
         2026-03-15, so the page values it at $4 and counts it in March's gains (its value at \
         February's end is the March window's start), where hledger excludes it as unpriced \
         at the start. AAA's February split agrees: $10 unrealised (12.5%) + $20 realised \
         (see `windowed_gain_splits_unrealised_and_realised_like_hledger`)",
    ),
];

/// One golden case.
struct Case {
    id: String,
    title: String,
    journal: Journal,
    args: Vec<String>,
    output: Value,
    output_e: Option<Value>,
}

fn basis_dir() -> PathBuf {
    common::fixtures_dir()
        .join("corpus")
        .join("hledger2")
        .join("basis")
}

fn served(file: &str) -> Journal {
    let path = basis_dir().join(file);
    let text = std::fs::read_to_string(&path).expect("journal");
    let raw = parse_journal(&text, file).expect("parses");
    lots::apply_journal(&raw)
}

fn cases() -> Vec<Case> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(basis_dir())
        .expect("basis corpus")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let golden: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("golden"))
                    .expect("golden JSON");
            Case {
                id: path
                    .file_stem()
                    .expect("stem")
                    .to_string_lossy()
                    .into_owned(),
                title: golden["title"].as_str().unwrap_or_default().to_string(),
                journal: served(golden["journal"].as_str().expect("journal name")),
                args: golden["args"]
                    .as_array()
                    .expect("args")
                    .iter()
                    .map(|arg| arg.as_str().expect("arg").to_string())
                    .collect(),
                output: golden["output"].clone(),
                output_e: Some(golden["output_e"].clone()).filter(|value| !value.is_null()),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The command line
// ---------------------------------------------------------------------------

/// What a case's command asks for, as far as the numbers go.
#[derive(Debug, Default)]
struct Opts {
    begin: Option<String>,
    /// `-e`: exclusive.
    end: Option<String>,
    /// `-p DATE`: a one-day period.
    period: Option<String>,
    lots: bool,
    depth: Option<usize>,
    value_in: Option<String>,
    /// `M` or `Q`.
    interval: Option<char>,
    change: bool,
    cumulative: bool,
    historical: bool,
    infer_prices: bool,
    /// Account patterns.
    accounts: Vec<String>,
    /// `cur:` patterns.
    commodities: Vec<String>,
    /// A `balance:`/`change:` query hides rows, so a commodity's rows may be
    /// partial.
    row_filter: bool,
}

/// Flags that change only how a report looks.
const DISPLAY_FLAGS: &[&str] = &[
    "-S",
    "--tree",
    "-t",
    "--no-elide",
    "-E",
    "--chart",
    "--round=none",
    "--no-total",
    // holdings-76: -B changes nothing in `holdings`.
    "-B",
    // the default valuation commodity, which Ledgeline chooses too
    "-V",
];

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts::default();
    let mut words = args.iter().skip(1);
    while let Some(word) = words.next() {
        let mut value = || {
            words
                .next()
                .cloned()
                .ok_or_else(|| format!("{word} wants a value"))
        };
        match word.as_str() {
            "-b" => opts.begin = Some(value()?),
            "-e" => opts.end = Some(value()?),
            "-p" => opts.period = Some(value()?),
            "--lots" => opts.lots = true,
            "--depth" => opts.depth = Some(value()?.parse().map_err(|_| "depth")?),
            "-X" => opts.value_in = Some(value()?),
            "-M" => opts.interval = Some('M'),
            "-Q" => opts.interval = Some('Q'),
            "--change" => opts.change = true,
            "--cumulative" => opts.cumulative = true,
            "-H" | "--historical" => opts.historical = true,
            "--infer-market-prices" => opts.infer_prices = true,
            "-c" | "--drop" | "--today" | "--pivot" => {
                value()?;
            }
            flag if DISPLAY_FLAGS.contains(&flag) => {}
            flag if flag.len() == 2
                && flag.starts_with('-')
                && flag[1..].parse::<usize>().is_ok() =>
            {
                opts.depth = flag[1..].parse().ok();
            }
            query if query.starts_with("cur:") => opts.commodities.push(query[4..].to_string()),
            query
                if query.starts_with("balance:")
                    || query.starts_with("change:")
                    || query.starts_with("not:") =>
            {
                opts.row_filter = true;
            }
            "--gain" | "--value=2000-02-01" => {}
            query if !query.starts_with('-') && query.contains(':') => {
                opts.accounts.push(query.to_string());
            }
            other => return Err(format!("unhandled argument {other:?}")),
        }
    }
    Ok(opts)
}

impl Opts {
    /// The report date (inclusive).
    fn as_of(&self) -> Result<String, String> {
        if let Some(day) = &self.period {
            return Ok(day.clone());
        }
        self.end
            .as_deref()
            .map(|end| add_days(&full_date(end), -1))
            .ok_or_else(|| "no pinned report date".to_string())
    }

    /// The day before the report's start, as `HoldingsScope::gain_since`
    /// (whose window is half-open) wants it, for a single-date report.
    fn gain_since(&self) -> Option<String> {
        if self.historical {
            return None;
        }
        self.period
            .as_deref()
            .or(self.begin.as_deref())
            .map(|start| add_days(&full_date(start), -1))
    }

    fn scope(&self, as_of: &str, gain_since: Option<String>) -> HoldingsScope {
        HoldingsScope {
            accounts: self.accounts.iter().cloned().collect(),
            mode: ScopeMode::Include,
            as_of: as_of.to_string(),
            gain_since,
            value_in: self.value_in.clone().map(Commodity::from),
            selection: self.commodities.iter().cloned().collect(),
            return_income: ReturnIncome::default(),
        }
    }

    fn in_scope(&self, account: &str, commodity: &str) -> bool {
        (self.accounts.is_empty()
            || self
                .accounts
                .iter()
                .any(|pattern| ledgeline_core::reports::account_matches(pattern, account)))
            && (self.commodities.is_empty() || self.commodities.iter().any(|c| c == commodity))
    }
}

/// `2000` → `2000-01-01`.
fn full_date(date: &str) -> String {
    match date.len() {
        4 => format!("{date}-01-01"),
        7 => format!("{date}-01"),
        _ => date.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Ledgeline's numbers
// ---------------------------------------------------------------------------

fn report(journal: &Journal, scope: &HoldingsScope) -> HoldingsReport {
    compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        scope,
    )
    .expect("holdings compute")
}

/// `account` clipped to `depth` parts.
fn clip(account: &str, depth: Option<usize>) -> String {
    match depth {
        Some(depth) => account.split(':').take(depth).collect::<Vec<_>>().join(":"),
        None => account.to_string(),
    }
}

/// Exact `n / d`, or zero for a zero `d`.
fn ratio(n: Dec, d: Dec) -> Dec {
    if d.is_zero() {
        return Dec::zero();
    }
    // A lot's cost can carry twenty places; twelve is far past any display.
    let (n, d) = (n.rounded_even(12).normalized(), d.normalized());
    [16, 12, 8]
        .into_iter()
        .find_map(|places| n.div(d, places).ok())
        .expect("division")
        .0
}

fn sum(values: impl IntoIterator<Item = Dec>) -> Dec {
    values
        .into_iter()
        .fold(Dec::zero(), |total, value| total.add(value).expect("sum"))
}

/// Whether hledger would value this holding: a `P` price, or any price under
/// `--infer-market-prices`.
fn priced_like_hledger(holding: &Holding, opts: &Opts) -> bool {
    holding
        .price
        .as_ref()
        .is_some_and(|price| opts.infer_prices || price.source == PriceSource::Directive)
}

// ---------------------------------------------------------------------------
// hledger's numbers
// ---------------------------------------------------------------------------

/// The amounts in one of hledger's display strings (`"$1,980.78"`,
/// `"$500, €450"`, `"2,25 €"`, `"0"`), read in the case's journal so its
/// commodity styles decide the decimal mark: (commodity, quantity) pairs, or
/// `None` for null.
fn shown(value: &Value, journal: &Journal) -> Option<Vec<(String, Dec)>> {
    let text = value.as_str()?;
    let styles = ledgeline_core::parse::JournalStyles::of(journal);
    let parts: Vec<&str> = text.split(", ").collect();
    let read = |part: &str| -> Option<(String, Dec)> {
        let entry = format!("2000-01-01\n    a  {part}\n    b\n");
        let parsed = ledgeline_core::parse::parse_journal_under(&entry, "shown", &styles).ok()?;
        let amount = parsed
            .transactions
            .first()?
            .postings
            .first()?
            .amounts
            .first()?
            .clone();
        Some((amount.commodity.to_string(), amount.quantity))
    };
    let amounts: Option<Vec<_>> = parts.iter().map(|part| read(part)).collect();
    amounts.or_else(|| read(text).map(|one| vec![one]))
}

/// hledger's `{decimalMantissa, decimalPlaces}` number.
fn number(value: &Value) -> Option<Dec> {
    Some(Dec::new(
        i128::from(value.get("decimalMantissa")?.as_i64()?),
        u32::try_from(value.get("decimalPlaces")?.as_u64()?).ok()?,
    ))
}

/// Ours, rounded to what hledger shows, equals what hledger shows, within
/// `slack` units of its last place (for a sum of rounded figures).
fn agrees(ours: Dec, shown: Dec, slack: i128) -> bool {
    let rounded = ours.rounded_even(shown.places);
    let ulp = Dec::new(1, shown.places);
    let diff = rounded.sub(shown).expect("diff").abs().expect("abs");
    diff <= Dec::new(slack, 0).mul(ulp).expect("slack")
}

/// A percentage shown to one place against ours.
fn pct_agrees(ours: f64, shown: Dec) -> bool {
    (ours - shown.floating_point()).abs() <= 0.05 + 1e-9
}

/// Collects the comparisons a case makes.
#[derive(Default)]
struct Check {
    problems: Vec<String>,
    compared: usize,
    price_fallbacks: usize,
}

impl Check {
    fn expect(&mut self, ok: bool, what: impl FnOnce() -> String) {
        self.compared += 1;
        if !ok {
            self.problems.push(what());
        }
    }

    /// One money column: hledger's display string against ours, by
    /// commodity. A zero on either side matches an absent other.
    fn money(
        &mut self,
        label: &str,
        hledger: Option<Vec<(String, Dec)>>,
        ours: &BTreeMap<String, Dec>,
        slack: i128,
    ) {
        let theirs: BTreeMap<String, Dec> = hledger
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, q)| !q.is_zero())
            .collect();
        let ours_nonzero: BTreeMap<&String, &Dec> =
            ours.iter().filter(|(_, q)| !q.is_zero()).collect();
        for (commodity, quantity) in &theirs {
            match ours.get(commodity) {
                Some(mine) => self.expect(agrees(*mine, *quantity, slack), || {
                    format!(
                        "{label}: hledger {commodity}{} vs ours {commodity}{}",
                        quantity.floating_point(),
                        mine.floating_point()
                    )
                }),
                None => self.expect(false, || {
                    format!(
                        "{label}: hledger {commodity}{}, ours has none in {commodity} ({ours:?})",
                        quantity.floating_point()
                    )
                }),
            }
        }
        for (commodity, mine) in ours_nonzero {
            if !theirs.contains_key(commodity) {
                // A figure that rounds away to nothing is what hledger hides.
                let rounded = mine.rounded_even(2);
                self.expect(rounded.is_zero(), || {
                    format!(
                        "{label}: ours {commodity}{}, hledger none",
                        mine.floating_point()
                    )
                });
            }
        }
    }
}

fn one(commodity: &str, quantity: Dec) -> BTreeMap<String, Dec> {
    BTreeMap::from([(commodity.to_string(), quantity)])
}

// ---------------------------------------------------------------------------
// holdings, single date
// ---------------------------------------------------------------------------

/// The lots a row of hledger's report covers.
fn row_lots<'a>(
    held: &'a [HeldLot],
    opts: &Opts,
    account: &str,
    commodity: &str,
) -> Vec<&'a HeldLot> {
    held.iter()
        .filter(|lot| lot.commodity.as_str() == commodity && opts.in_scope(&lot.account, commodity))
        .filter(|lot| {
            if opts.lots {
                lot.lot_account == account
            } else {
                clip(&lot.account, opts.depth) == account
            }
        })
        .collect()
}

fn single_date(case: &Case, opts: &Opts, check: &mut Check) -> Result<(), String> {
    let journal = &case.journal;
    let as_of = opts.as_of()?;
    let gain_since = opts.gain_since();
    let report = report(journal, &opts.scope(&as_of, gain_since.clone()));
    let base = report.base.clone();
    let held = held_lots(journal, &as_of).map_err(|e| e.to_string())?;
    let realised = realised_gains(&journal.transactions, gain_since.as_deref(), &as_of)
        .map_err(|e| e.to_string())?;
    let rows = case
        .output_e
        .as_ref()
        .unwrap_or(&case.output)
        .as_array()
        .cloned()
        .unwrap_or_default();
    let holding_of = |symbol: &str| report.holdings.iter().find(|h| h.symbol == symbol);
    // Weight is a share of every priced holding.
    let priced_total = sum(report
        .holdings
        .iter()
        .filter(|h| priced_like_hledger(h, opts))
        .filter_map(|h| h.market_value));
    // A cost hledger shows in the valuation commodity, converted from the
    // lots' own.
    let converted = |lots: &[&HeldLot]| {
        opts.value_in
            .as_ref()
            .is_some_and(|v| lots.iter().any(|lot| lot.unit_cost.commodity.as_str() != v))
    };

    for row in &rows {
        let account = row["account"].as_str().unwrap_or_default();
        let commodity = row["commodity"].as_str().unwrap_or_default();
        let label = |column: &str| format!("{account} {commodity} {column}");
        let units = number(&row["units"]).ok_or("row without units")?;
        let lots = row_lots(&held, opts, account, commodity);
        let our_units = sum(lots.iter().map(|lot| lot.units));
        check.expect(our_units.sub(units).expect("sub").is_zero(), || {
            format!(
                "{}: hledger {} vs ours {}",
                label("units"),
                units.floating_point(),
                our_units.floating_point()
            )
        });
        let mut costs: BTreeMap<String, Dec> = BTreeMap::new();
        for lot in &lots {
            let slot = costs
                .entry(lot.unit_cost.commodity.to_string())
                .or_insert_with(Dec::zero);
            *slot = slot.add(lot.cost).expect("cost");
        }
        if !converted(&lots) {
            check.money(
                &label("total cost"),
                shown(&row["totalcost"], journal),
                &costs,
                0,
            );
            if let (Some(shown_unit), [(cost_commodity, cost)]) = (
                shown(&row["unitcost"], journal),
                costs.iter().collect::<Vec<_>>().as_slice(),
            ) {
                check.money(
                    &label("unit cost"),
                    Some(shown_unit),
                    &one(cost_commodity, ratio(**cost, our_units)),
                    0,
                );
            }
        }
        // Realised: per held lot with --lots (a closed lot's is reconciled
        // per account below), else the account's.
        let our_realised: BTreeMap<String, Dec> = if opts.lots && units.is_zero() {
            continue;
        } else if opts.lots {
            lots.iter()
                .filter_map(|lot| lot.realised.as_ref())
                .map(|gain| (gain.commodity.to_string(), gain.quantity))
                .collect()
        } else {
            let mut by: BTreeMap<String, Dec> = BTreeMap::new();
            for gain in realised.iter().filter(|gain| {
                gain.commodity.as_str() == commodity
                    && clip(&gain.account, opts.depth) == account
                    && opts.in_scope(&gain.account, commodity)
            }) {
                let slot = by
                    .entry(gain.gain.commodity.to_string())
                    .or_insert_with(Dec::zero);
                *slot = slot.add(gain.gain.quantity).expect("realised");
            }
            by
        };
        check.money(
            &label("realised"),
            shown(&row["rgain"], journal),
            &our_realised,
            0,
        );

        // Valuation, at the price the Holdings page found for the symbol.
        if units.is_zero() {
            continue;
        }
        let holding = holding_of(commodity);
        let price = holding.and_then(|h| h.price.as_ref());
        let hledger_value = shown(&row["totalvalue"], journal);
        match (&hledger_value, price) {
            (None, Some(price)) if price.source == PriceSource::Cost && !opts.infer_prices => {
                check.price_fallbacks += 1;
            }
            (None, None) => {}
            (None, Some(_)) => check.expect(false, || {
                format!("{}: hledger has none, ours is priced", label("value"))
            }),
            (Some(_), None) => check.expect(false, || {
                format!("{}: hledger values it, ours has no price", label("value"))
            }),
            (Some(_), Some(price)) => {
                let value = our_units.mul(price.qty).expect("value");
                check.money(
                    &label("unit price"),
                    shown(&row["unitprice"], journal),
                    &one(&base, price.qty),
                    0,
                );
                check.money(
                    &label("value"),
                    hledger_value.clone(),
                    &one(&base, value),
                    0,
                );
                // Unrealised: since acquisition (the lots' cost) unless a
                // window; a window's is compared per commodity below.
                if gain_since.is_none()
                    && let Some(cost) = costs.get(&base).filter(|_| costs.len() == 1)
                {
                    let gain = value.sub(*cost).expect("gain");
                    check.money(
                        &label("unrealised"),
                        shown(&row["ugain"], journal),
                        &one(&base, gain),
                        0,
                    );
                    if let Some(pct) = number(&row["ugainpct"])
                        && !cost.is_zero()
                    {
                        let ours = gain.floating_point() / cost.floating_point() * 100.0;
                        check.expect(pct_agrees(ours, pct), || {
                            format!(
                                "{}: hledger {} vs ours {ours:.2}",
                                label("unrealised %"),
                                pct.floating_point()
                            )
                        });
                    }
                }
                if let Some(weight) = number(&row["weight"])
                    && !priced_total.is_zero()
                {
                    let ours = value.floating_point() / priced_total.floating_point() * 100.0;
                    check.expect(pct_agrees(ours, weight), || {
                        format!(
                            "{}: hledger {} vs ours {ours:.2}",
                            label("weight"),
                            weight.floating_point()
                        )
                    });
                }
            }
        }
    }

    // With --lots, a closed lot's realised gain is only on its own (-E)
    // row, and Ledgeline keeps it per account (`realised_gains`, what the
    // lots view lists): every lot row's RGain, summed per account, against it.
    if opts.lots {
        let mut theirs: BTreeMap<(String, String), Vec<(String, Dec)>> = BTreeMap::new();
        for row in &rows {
            let lot_account = row["account"].as_str().unwrap_or_default();
            let account = lot_account
                .rfind(":{")
                .map_or(lot_account, |at| &lot_account[..at]);
            let commodity = row["commodity"].as_str().unwrap_or_default();
            theirs
                .entry((account.to_string(), commodity.to_string()))
                .or_default()
                .extend(shown(&row["rgain"], journal).unwrap_or_default());
        }
        for ((account, commodity), gains) in theirs {
            let mut ours: BTreeMap<String, Dec> = BTreeMap::new();
            for gain in realised
                .iter()
                .filter(|g| g.account == account && g.commodity.as_str() == commodity)
            {
                let slot = ours
                    .entry(gain.gain.commodity.to_string())
                    .or_insert_with(Dec::zero);
                *slot = slot.add(gain.gain.quantity).expect("realised");
            }
            let mut summed: BTreeMap<String, Dec> = BTreeMap::new();
            for (c, q) in gains {
                let slot = summed.entry(c).or_insert_with(Dec::zero);
                *slot = slot.add(q).expect("sum");
            }
            check.money(
                &format!("{account} {commodity} realised (all lots)"),
                Some(summed.into_iter().collect()),
                &ours,
                1,
            );
        }
    }

    // Per commodity: the rows' sums against the page's Holding.
    if opts.row_filter {
        return Ok(());
    }
    let mut symbols: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for row in &rows {
        if number(&row["units"]).is_some_and(|units| !units.is_zero()) {
            symbols
                .entry(row["commodity"].as_str().unwrap_or_default())
                .or_default()
                .push(row);
        }
    }
    // The same set of holdings (an empty report included).
    for holding in &report.holdings {
        check.expect(symbols.contains_key(holding.symbol.as_str()), || {
            format!(
                "{}: Ledgeline holds {} shares, hledger shows no holding",
                holding.symbol,
                holding.shares.floating_point()
            )
        });
    }
    check.expect(!report.holdings.is_empty() || symbols.is_empty(), || {
        "Ledgeline holds nothing, hledger shows holdings".to_string()
    });
    for (symbol, rows) in symbols {
        let label = |column: &str| format!("{symbol} (all rows) {column}");
        let Some(holding) = holding_of(symbol) else {
            check.expect(false, || {
                format!("{symbol}: hledger holds it, Ledgeline does not")
            });
            continue;
        };
        let units = sum(rows.iter().filter_map(|row| number(&row["units"])));
        check.expect(holding.shares.sub(units).expect("sub").is_zero(), || {
            format!(
                "{}: hledger {} vs ours {}",
                label("shares"),
                units.floating_point(),
                holding.shares.floating_point()
            )
        });
        // A sum of n rounded figures can be off by n − 1 in the last place.
        let slack = i128::try_from(rows.len()).unwrap_or(1) - 1;
        let summed = |column: &str| -> Option<Vec<(String, Dec)>> {
            let mut by: BTreeMap<String, Dec> = BTreeMap::new();
            for row in &rows {
                for (commodity, quantity) in shown(&row[column], &case.journal)? {
                    let slot = by.entry(commodity).or_insert_with(Dec::zero);
                    *slot = slot.add(quantity).expect("sum");
                }
            }
            Some(by.into_iter().collect())
        };
        // Basis: only when hledger's cost is one commodity, the page's base.
        let cost = summed("totalcost");
        if let Some([(commodity, _)]) = cost.as_deref()
            && *commodity == base
        {
            match holding.basis {
                Some(basis) => {
                    check.money(&label("basis"), cost.clone(), &one(&base, basis), slack);
                    if let Some(avg) = rows
                        .first()
                        .filter(|_| rows.len() == 1)
                        .and_then(|row| shown(&row["unitcost"], &case.journal))
                    {
                        check.money(
                            &label("avg cost"),
                            Some(avg),
                            &one(&base, ratio(basis, holding.shares)),
                            0,
                        );
                    }
                }
                None => check.expect(false, || {
                    format!("{}: hledger {cost:?}, ours unknown", label("basis"))
                }),
            }
        } else if cost.as_ref().is_some_and(|c| c.len() == 1) {
            check.expect(false, || {
                format!(
                    "{}: hledger {cost:?}, ours {:?} in {base}",
                    label("basis"),
                    holding.basis.map(|b| b.floating_point())
                )
            });
        }
        let all_valued = rows.iter().all(|row| !row["totalvalue"].is_null());
        if all_valued && priced_like_hledger(holding, opts) {
            if let Some(mv) = holding.market_value {
                check.money(
                    &label("value"),
                    summed("totalvalue"),
                    &one(&base, mv),
                    slack,
                );
            }
            match holding.gain {
                Some(gain) => {
                    check.money(&label("gain"), summed("ugain"), &one(&base, gain), slack);
                }
                None => check.expect(false, || format!("{}: ours unknown", label("gain"))),
            }
            if rows.len() == 1
                && let (Some(pct), Some(ours)) = (number(&rows[0]["ugainpct"]), holding.gain_pct)
            {
                check.expect(pct_agrees(ours, pct), || {
                    format!(
                        "{}: hledger {} vs ours {ours:.2}",
                        label("gain %"),
                        pct.floating_point()
                    )
                });
            }
        }
    }

    // Realised, per commodity: every row's RGain (closed positions' zero-unit
    // rows included) against the page's Holding, or its closed position.
    let mut realised_rows: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for row in &rows {
        realised_rows
            .entry(row["commodity"].as_str().unwrap_or_default())
            .or_default()
            .push(row);
    }
    for (symbol, rows) in realised_rows {
        let ours = report
            .holdings
            .iter()
            .find(|h| h.symbol == symbol)
            .map(|h| h.realised)
            .or_else(|| {
                report
                    .closed
                    .iter()
                    .find(|c| c.symbol == symbol)
                    .map(|c| c.realised)
            })
            .unwrap_or(Some(Dec::zero()));
        let mut theirs: BTreeMap<String, Dec> = BTreeMap::new();
        for (commodity, quantity) in rows
            .iter()
            .filter_map(|row| shown(&row["rgain"], journal))
            .flatten()
        {
            let slot = theirs.entry(commodity).or_insert_with(Dec::zero);
            *slot = slot.add(quantity).expect("sum");
        }
        // Only a gain in the page's base is comparable.
        if theirs.keys().any(|commodity| *commodity != base) {
            continue;
        }
        let slack = i128::try_from(rows.len()).unwrap_or(1) - 1;
        match ours {
            Some(ours) => check.money(
                &format!("{symbol} (all rows) realised"),
                Some(theirs.into_iter().collect()),
                &one(&base, ours),
                slack,
            ),
            None => check.expect(false, || format!("{symbol} realised: ours unknown")),
        }
    }
    // The totals row's RGain: hledger's includes closed positions; the page's
    // totals must too.
    let realised_total = sum(rows
        .iter()
        .filter_map(|row| shown(&row["rgain"], journal))
        .flatten()
        .filter(|(commodity, _)| *commodity == base)
        .map(|(_, quantity)| quantity));
    check.money(
        "totals realised",
        Some(vec![(base.clone(), realised_total)]),
        &one(&base, report.totals.realised.unwrap_or_else(Dec::zero)),
        i128::try_from(rows.len()).unwrap_or(1),
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// holdings, report interval
// ---------------------------------------------------------------------------

/// The first day of the period of `interval` holding `date`.
fn period_start(date: &str, interval: char) -> String {
    let (year, month) = (&date[..4], date[5..7].parse::<u32>().unwrap_or(1));
    let month = if interval == 'Q' {
        (month - 1) / 3 * 3 + 1
    } else {
        month
    };
    format!("{year}-{month:02}-01")
}

fn interval(case: &Case, opts: &Opts, check: &mut Check) -> Result<(), String> {
    let journal = &case.journal;
    let periods = case.output.as_array().cloned().unwrap_or_default();
    let first_date = periods
        .first()
        .and_then(|p| p["date"].as_str())
        .ok_or("no periods")?;
    let start = opts
        .begin
        .as_deref()
        .map(full_date)
        .unwrap_or_else(|| period_start(first_date, opts.interval.unwrap_or('M')));
    let mut previous = add_days(&start, -1);
    for period in &periods {
        let date = period["date"].as_str().ok_or("period without date")?;
        let label = |column: &str| format!("{date} {column}");
        // hledger's period gains: since acquisition by default, since the
        // report start with --cumulative, in the period with --change.
        let since = if opts.change {
            Some(previous.clone())
        } else if opts.cumulative {
            Some(add_days(&start, -1))
        } else {
            None
        };
        previous = date.to_string();
        let report = report(journal, &opts.scope(date, since.clone()));
        let base = report.base.clone();
        let basis = sum(report.holdings.iter().filter_map(|h| h.basis));
        check.money(
            &label("total cost"),
            shown(&period["totalcost"], journal),
            &one(&base, basis),
            0,
        );
        let priced: Vec<&Holding> = report
            .holdings
            .iter()
            .filter(|h| priced_like_hledger(h, opts))
            .collect();
        let fallback: BTreeSet<&str> = report
            .holdings
            .iter()
            .filter(|h| !priced_like_hledger(h, opts) && h.price.is_some())
            .map(|h| h.symbol.as_str())
            .collect();
        check.price_fallbacks += fallback.len();
        let unpriced: BTreeSet<&str> = report
            .holdings
            .iter()
            .filter(|h| !priced_like_hledger(h, opts))
            .map(|h| h.symbol.as_str())
            .collect();
        let theirs: BTreeSet<&str> = period["unpriced"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        check.expect(unpriced == theirs, || {
            format!(
                "{}: hledger {theirs:?} vs ours {unpriced:?}",
                label("unpriced")
            )
        });
        let value = sum(priced.iter().filter_map(|h| h.market_value));
        check.money(
            &label("value"),
            shown(&period["totalvalue"], journal),
            &one(&base, value),
            0,
        );
        let gains: Vec<(Dec, Dec)> = priced
            .iter()
            .filter_map(|h| Some((h.gain?, h.market_value?)))
            .collect();
        let gain = sum(gains.iter().map(|(g, _)| *g));
        if !period["ugain"].is_null() {
            check.money(
                &label("unrealised"),
                shown(&period["ugain"], journal),
                &one(&base, gain),
                0,
            );
        }
        if let Some(pct) = number(&period["ugainpct"]) {
            let reference = sum(gains.iter().map(|(g, mv)| mv.sub(*g).expect("reference")));
            let ours = gain.floating_point() / reference.floating_point() * 100.0;
            check.expect(pct_agrees(ours, pct), || {
                format!(
                    "{}: hledger {} vs ours {ours:.2}",
                    label("unrealised %"),
                    pct.floating_point()
                )
            });
        }
        let realised = realised_gains(&journal.transactions, since.as_deref(), date)
            .map_err(|e| e.to_string())?;
        let mut ours_realised: BTreeMap<String, Dec> = BTreeMap::new();
        for gain in realised
            .iter()
            .filter(|g| opts.in_scope(&g.account, g.commodity.as_str()))
        {
            let slot = ours_realised
                .entry(gain.gain.commodity.to_string())
                .or_insert_with(Dec::zero);
            *slot = slot.add(gain.gain.quantity).expect("realised");
        }
        check.money(
            &label("realised"),
            shown(&period["rgain"], journal),
            &ours_realised,
            0,
        );
        // …and the page's own figure, closed positions included.
        check.money(
            &label("page realised"),
            shown(&period["rgain"], journal),
            &one(&base, report.totals.realised.unwrap_or_else(Dec::zero)),
            0,
        );
        if let Some(units) = number(&period["units"]) {
            let shares = sum(report.holdings.iter().map(|h| h.shares));
            check.expect(shares.sub(units).expect("sub").is_zero(), || {
                format!(
                    "{}: hledger {} vs ours {}",
                    label("units"),
                    units.floating_point(),
                    shares.floating_point()
                )
            });
            check.money(
                &label("avg cost"),
                shown(&period["avgcost"], journal),
                &one(&base, ratio(basis, shares)),
                0,
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// bal --gain
// ---------------------------------------------------------------------------

/// `bal -M --gain` per account: the page's unrealised gain for that account
/// at each period end, historical, or as the change over the period
/// (default) or since the report start (`--cumulative`).
fn balance_gain(case: &Case, opts: &Opts, check: &mut Check) -> Result<(), String> {
    let journal = &case.journal;
    let output = &case.output;
    let ends: Vec<String> = output["prDates"]
        .as_array()
        .ok_or("no prDates")?
        .iter()
        .filter_map(|span| span[1]["contents"].as_str())
        .map(|end| add_days(end, -1))
        .collect();
    let first_start = output["prDates"][0][0]["contents"]
        .as_str()
        .ok_or("no start")?;
    let before = add_days(first_start, -1);
    for row in output["prRows"].as_array().ok_or("no rows")? {
        let account = row["prrName"].as_str().unwrap_or_default();
        let amounts = row["prrAmounts"].as_array().ok_or("no amounts")?;
        let gain_on = |date: &str, commodity: &str| -> Option<Dec> {
            let scope = HoldingsScope {
                accounts: BTreeSet::from([account.to_string()]),
                value_in: Some(Commodity::from(commodity.to_string())),
                ..opts.scope(date, None)
            };
            let report = report(journal, &scope);
            report
                .holdings
                .iter()
                .map(|h| h.gain)
                .try_fold(Dec::zero(), |total, gain| total.add(gain?).ok())
        };
        for (index, cell) in amounts.iter().enumerate() {
            let theirs: Vec<(String, Dec)> = cell
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|amount| {
                    Some((
                        amount["acommodity"].as_str()?.to_string(),
                        number(&amount["aquantity"])?,
                    ))
                })
                .collect();
            let commodity = theirs
                .first()
                .map(|(c, _)| c.clone())
                .unwrap_or_else(|| "A".to_string());
            let at = |date: &str| gain_on(date, &commodity);
            let ours = if opts.historical {
                at(&ends[index])
            } else {
                let from = if opts.cumulative || index == 0 {
                    before.clone()
                } else {
                    ends[index - 1].clone()
                };
                at(&ends[index])
                    .zip(at(&from))
                    .and_then(|(end, start)| end.sub(start).ok())
            };
            let label = format!("{account} {}", ends[index]);
            match ours {
                Some(ours) => check.money(&label, Some(theirs), &one(&commodity, ours), 0),
                None => check.expect(false, || format!("{label}: ours unknown")),
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The test
// ---------------------------------------------------------------------------

fn run(case: &Case) -> Result<Check, String> {
    let opts = parse_opts(&case.args)?;
    let mut check = Check::default();
    match case.args.first().map(String::as_str) {
        Some("holdings") if opts.interval.is_some() => interval(case, &opts, &mut check)?,
        Some("holdings") => single_date(case, &opts, &mut check)?,
        Some("bal") => balance_gain(case, &opts, &mut check)?,
        other => return Err(format!("unhandled command {other:?}")),
    }
    Ok(check)
}

#[test]
fn basis_corpus_matches_hledger2() {
    let only = std::env::var("BASIS_ONLY").ok();
    let mut agreed = 0;
    let mut comparisons = 0;
    let mut fallbacks = 0;
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    let mut skipped = 0;
    for case in cases() {
        if only.as_deref().is_some_and(|o| !case.id.contains(o)) {
            continue;
        }
        if SKIPPED.iter().any(|(id, _)| *id == case.id) {
            skipped += 1;
            continue;
        }
        let known = DIVERGENCES
            .iter()
            .find(|(id, _)| *id == case.id)
            .map(|(_, why)| *why);
        let outcome = run(&case).and_then(|check| {
            comparisons += check.compared;
            fallbacks += check.price_fallbacks;
            if check.compared == 0 {
                Err("compared nothing".to_string())
            } else if check.problems.is_empty() {
                Ok(())
            } else {
                Err(check.problems.join("; "))
            }
        });
        match (known, outcome) {
            (None, Ok(())) => agreed += 1,
            (None, Err(message)) => {
                problems.push(format!("{} ({}): {message}", case.id, case.title));
            }
            (Some(why), Err(message)) => notes.push(format!("{} [{why}] -> {message}", case.id)),
            (Some(why), Ok(())) => problems.push(format!(
                "{}: now agrees with hledger 2 — remove it from DIVERGENCES (was: {why})",
                case.id
            )),
        }
    }
    println!(
        "basis corpus: {agreed} agree, {} known divergences, {skipped} skipped; \
         {comparisons} numbers compared, {fallbacks} holdings valued by the price fallback",
        notes.len()
    );
    for note in &notes {
        println!("  DIVERGES {note}");
    }
    assert!(
        problems.is_empty(),
        "{} basis parity problems:\n  - {}",
        problems.len(),
        problems.join("\n  - ")
    );
}

#[test]
fn every_skip_and_divergence_names_a_case() {
    let ids: BTreeSet<String> = cases().into_iter().map(|case| case.id).collect();
    for (id, _) in SKIPPED.iter().chain(DIVERGENCES) {
        assert!(ids.contains(*id), "{id} is not in the basis corpus");
    }
}

/// The non-lot case (hledger 2.0's `journal/gain.test` #8, extended):
/// buy 10 AAPL @ $50, buy 10 @ $60, sell 5 @ $70, no `lots:` tag, AAPL at
/// $72. Verified on hledger 2.0 and 1.52.4, which agree:
///
/// - `bal -B assets:stocks` is **$750**: the buys at cost minus the sale's
///   proceeds (`$500 + $600 − $350`). It is a net-cash-in figure, not the
///   cost of the 15 shares still held.
/// - `bal --gain assets:stocks` is **$330**: value ($1,080) minus that $750,
///   so realised and unrealised gain folded into one number.
/// - `holdings` shows nothing: hledger 2 reports holdings only for lot-tracked
///   commodities.
///
/// The Holdings page reports the 15 shares at their **average cost, $825**
/// (`$1,100 × 15/20`), so an unrealised gain of $255, and the sale's
/// **realised gain, $75** (`5 × ($70 − $55)`), which is also the gap between
/// the two bases: `$255 + $75` is hledger's $330, the same total, split. With a
/// `lots:` tag (FIFO) hledger 2 would say $850 basis, $230 unrealised, $100
/// realised: the same $330 again, split by the lots sold.
///
/// Intentional: a non-lot book has no lot selection to follow, and the cost
/// of the shares still held is what a Gain % needs; hledger's `-B` is a
/// balance at cost, not a basis.
#[test]
fn bare_cost_basis_is_average_cost_and_realised_closes_the_gap() {
    let text = "\
2026-01-01 opening
    assets:cash     $10000
    equity:start

2026-01-15 buy
    assets:stocks    10 AAPL @ $50
    assets:cash

2026-02-01 buy
    assets:stocks    10 AAPL @ $60
    assets:cash

2026-03-01 sell
    assets:stocks    -5 AAPL @ $70
    assets:cash

P 2026-03-31 AAPL $72
";
    let journal = lots::apply_journal(&parse_journal(text, "nonlot.journal").expect("parses"));
    let dollars = |n: i128| Dec::new(n, 0);

    // hledger's `bal -B assets:stocks`: $750, in Ledgeline's reports too.
    let at_cost = account_totals(
        &journal.transactions,
        &PostingFilter {
            to: Some("2026-03-31"),
            at_cost: true,
            ..PostingFilter::default()
        },
    )
    .expect("totals");
    let balance_at_cost = at_cost["assets:stocks"]
        .get(&Commodity::from("$"))
        .expect("a $ balance");
    assert_eq!(balance_at_cost.normalized(), dollars(750));

    // The Holdings page: average cost $825.
    let scope = HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: "2026-03-31".to_string(),
        gain_since: None,
        value_in: None,
        selection: BTreeSet::new(),
        return_income: ReturnIncome::default(),
    };
    let report = report(&journal, &scope);
    let aapl = &report.holdings[0];
    assert_eq!(aapl.symbol, "AAPL");
    assert_eq!(aapl.shares, dollars(15));
    let basis = aapl.basis.expect("known basis");
    assert_eq!(basis.normalized(), dollars(825));
    let value = aapl.market_value.expect("priced");
    assert_eq!(value.normalized(), dollars(1080));
    let unrealised = aapl.gain.expect("gain");
    assert_eq!(unrealised.normalized(), dollars(255));

    // The page's realised gain: the sale's  less the average cost of the
    // 5 shares sold (),  — also the gap between the two bases.
    let realised = aapl.realised.expect("realised");
    assert_eq!(realised.normalized(), dollars(75));
    assert_eq!(
        basis.sub(balance_at_cost).expect("gap").normalized(),
        dollars(75)
    );
    assert_eq!(
        report.totals.realised.map(Dec::normalized),
        Some(dollars(75))
    );

    // hledger's `bal --gain` () is value minus its `-B`; the page's
    // unrealised plus realised is the same total.
    let hledger_gain = value.sub(balance_at_cost).expect("gain");
    assert_eq!(hledger_gain.normalized(), dollars(330));
    assert_eq!(
        unrealised.add(realised).expect("sum").normalized(),
        hledger_gain.normalized()
    );
}

/// hledger 2.0's `journal/gain.test` #8 and #9 (bare `@`, no lots), from the
/// goldens: hledger's `--gain` is value minus the balance at cost (`-B`),
/// which Ledgeline's reports reproduce; the page's unrealised plus realised
/// gain is the same total, as above.
#[test]
fn gain_test_8_and_9_are_value_minus_balance_at_cost() {
    for id in ["gain-08", "gain-09"] {
        let case = cases()
            .into_iter()
            .find(|case| case.id == id)
            .expect("golden");
        let theirs = number(&case.output[1][0]["aquantity"]).expect("hledger's total");
        let at_cost = account_totals(
            &case.journal.transactions,
            &PostingFilter {
                to: Some("2023-12-31"),
                accounts: Some(&["assets:stock".to_string()]),
                at_cost: true,
                ..PostingFilter::default()
            },
        )
        .expect("totals");
        let usd = Commodity::from("USD");
        let balance = at_cost
            .get("assets:stock")
            .and_then(|m| m.get(&usd))
            .unwrap_or_else(Dec::zero);
        let scope = HoldingsScope {
            accounts: BTreeSet::from(["assets:stock".to_string()]),
            mode: ScopeMode::Include,
            as_of: "2023-12-31".to_string(),
            gain_since: None,
            value_in: Some(usd),
            selection: BTreeSet::new(),
            return_income: ReturnIncome::default(),
        };
        let report = report(&case.journal, &scope);
        let value = report.totals.market_value;
        assert_eq!(
            value.sub(balance).expect("gain").normalized(),
            theirs.normalized(),
            "{id}: hledger's --gain is value minus -B"
        );
        let unrealised = sum(report.holdings.iter().filter_map(|h| h.gain));
        let realised = report.totals.realised.expect("realised");
        // #8: 5 left at $10 average, $15 each → $25 unrealised, $10 realised.
        // #9: nothing held, so nothing unrealised; the closed position's $25
        // is all realised. Either way the two sum to hledger's `--gain`.
        let (expected_unrealised, expected_realised) =
            if id == "gain-08" { (25, 10) } else { (0, 25) };
        assert_eq!(
            unrealised.normalized(),
            Dec::new(expected_unrealised, 0),
            "{id}"
        );
        assert_eq!(
            realised.normalized(),
            Dec::new(expected_realised, 0),
            "{id}"
        );
        assert_eq!(
            unrealised.add(realised).expect("sum").normalized(),
            theirs.normalized(),
            "{id}: unrealised + realised is hledger's --gain"
        );
    }
}

/// A gain window (`-b`, the page's `gain_since`) over a holding sold in part
/// and one sold out. hledger 2.0's figures, verified 2026-12-05:
///
/// - holdings-62's journal (10 AAA @ $10; 4 sold @ $15 on 2026-02-15; `P`
///   $12 on 01-31, $15 on 02-28), `holdings -b 2026-02-01 -e 2026-03-01`:
///   UGain **$10** (12.5%: over $120 at the start plus the net cost added,
///   −$40 of basis sold), RGain **$20**.
/// - holdings-79's (case 79): A's UGain **$75** (38.5%); B, sold out in the
///   window, is a zero-units row with RGain **$5**, in the totals' RGain.
///
/// The page splits a window's gain the same way. Before the 2026-12-05 change
/// it reported AAA's as one $30 (50%) and dropped B's $5 with B's row.
#[test]
fn windowed_gain_splits_unrealised_and_realised_like_hledger() {
    let window = |id: &str| {
        let case = cases()
            .into_iter()
            .find(|case| case.id == id)
            .expect("golden");
        let scope = HoldingsScope {
            gain_since: Some("2026-01-31".to_string()),
            ..whole_book("2026-02-28")
        };
        report(&case.journal, &scope)
    };
    let pct_is = |pct: Option<f64>, expected: f64| pct.is_some_and(|p| (p - expected).abs() < 0.05);

    let partial = window("holdings-62");
    let aaa = &partial.holdings[0];
    assert_eq!(aaa.gain.map(Dec::normalized), Some(Dec::new(10, 0)));
    assert!(pct_is(aaa.gain_pct, 12.5), "{:?}", aaa.gain_pct);
    assert_eq!(aaa.realised.map(Dec::normalized), Some(Dec::new(20, 0)));
    assert_eq!(
        partial.totals.realised.map(Dec::normalized),
        Some(Dec::new(20, 0))
    );

    let sold_out = window("holdings-79");
    assert_eq!(
        partial_symbols(&sold_out),
        vec!["A"],
        "B, sold out in the window, has no row"
    );
    let a = &sold_out.holdings[0];
    assert_eq!(a.gain.map(Dec::normalized), Some(Dec::new(75, 0)));
    assert!(pct_is(a.gain_pct, 38.5), "{:?}", a.gain_pct);
    let closed: Vec<(&str, Option<Dec>)> = sold_out
        .closed
        .iter()
        .map(|c| (c.symbol.as_str(), c.realised.map(Dec::normalized)))
        .collect();
    assert_eq!(
        closed,
        vec![("B", Some(Dec::new(5, 0)))],
        "B's $5 realised in the window"
    );
    assert_eq!(
        sold_out.totals.realised.map(Dec::normalized),
        Some(Dec::new(5, 0)),
        "the totals count the closed position"
    );
}

/// A scope of every account, as of `as_of`.
fn whole_book(as_of: &str) -> HoldingsScope {
    HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: as_of.to_string(),
        gain_since: None,
        value_in: None,
        selection: BTreeSet::new(),
        return_income: ReturnIncome::default(),
    }
}

/// hledger 2.0's `query-amt.test` #7/#8: on a lot book, `-B` converts a lot
/// posting at its cost basis, and a sale from two lots (FIFO: 10 @ $10 and
/// 5 @ $20) at the basis of the lots it sold, $200. So `bal -B
/// assets:broker` is **$100** (verified with hledger 2.0; 1.52 refuses this
/// journal), the basis of the 5 BBB still held — the same number as the
/// Holdings page's basis, where on a non-lot book the two differ (see
/// `bare_cost_basis_is_average_cost_and_realised_closes_the_gap`).
#[test]
fn balance_at_cost_of_a_lot_book_is_the_basis_still_held() {
    let path = common::fixtures_dir().join("corpus/hledger2/lots/query-amt-06.journal");
    let text = std::fs::read_to_string(&path).expect("fixture");
    let journal =
        lots::apply_journal(&parse_journal(&text, "query-amt-06.journal").expect("parses"));
    let broker = ["assets:broker".to_string()];
    let at_cost = account_totals(
        &journal.transactions,
        &PostingFilter {
            accounts: Some(&broker),
            at_cost: true,
            ..PostingFilter::default()
        },
    )
    .expect("totals");
    let dollars = Commodity::from("$");
    assert_eq!(
        at_cost["assets:broker"].get(&dollars).map(Dec::normalized),
        Some(Dec::new(100, 0))
    );
    let scope = HoldingsScope {
        accounts: BTreeSet::from(["assets:broker".to_string()]),
        ..whole_book("2026-12-31")
    };
    let report = report(&journal, &scope);
    let bbb = &report.holdings[0];
    assert_eq!((bbb.symbol.as_str(), bbb.shares), ("BBB", Dec::new(5, 0)));
    assert_eq!(bbb.basis.map(Dec::normalized), Some(Dec::new(100, 0)));
}

/// hledger 2.0's `roi.test` #42/#43: buy 10 AAPL {$10} for $100, sell them
/// all at $15 for $150 with an explicit `revenues:gain  -$50`. hledger's
/// `roi --inv assets:broker` counts a lot sale's cash flow at its cost basis,
/// so the gain counts only when `--pnl revenues:gain` names its posting
/// (#42: PnL $50, TWR 50%); without it (#43) the sale is a $100 withdrawal and
/// the return is 0%.
///
/// The Holdings page's flows (its benchmark and time-weighted return) take a
/// sale at its proceeds: +$100 in, −$150 out, a 50% return with no setting,
/// #42's figure. Intentional: the proceeds are what left the holdings.
#[test]
fn a_lot_sale_leaves_the_holdings_at_its_proceeds() {
    let text = "\
2024-01-01 buy
    assets:cash        -$100
    assets:broker      10 AAPL {$10}

P 2024-06-01 AAPL $15

2024-06-01 sell
    assets:broker      -10 AAPL {$10} @ $15
    assets:cash         $150
    revenues:gain      -$50
";
    let journal = lots::apply_journal(&parse_journal(text, "roi-42.journal").expect("parses"));
    let flows = ledgeline_core::holdings::holdings_flows(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &whole_book("2024-12-31"),
        None,
    )
    .expect("flows");
    let flows: Vec<(&str, Dec)> = flows
        .flows
        .iter()
        .map(|flow| (flow.date.as_str(), flow.amount.normalized()))
        .collect();
    assert_eq!(
        flows,
        vec![
            ("2024-01-01", Dec::new(100, 0)),
            ("2024-06-01", Dec::new(-150, 0))
        ]
    );
    // Before the sale the page's basis is the lot's $100.
    let held = report(&journal, &whole_book("2024-05-31"));
    assert_eq!(
        held.holdings[0].basis.map(Dec::normalized),
        Some(Dec::new(100, 0))
    );
}

fn partial_symbols(report: &HoldingsReport) -> Vec<&str> {
    report.holdings.iter().map(|h| h.symbol.as_str()).collect()
}

/// The sample journal (no lots), as of 2026-07-08: each holding's unrealised
/// plus realised gain is hledger's `bal --gain` for its account, the same in
/// hledger 2.0 and 1.52.4 (verified 2026-12-05, `bal --gain -e 2026-07-09`):
/// VTI $793.15 (17 left: $589.39 unrealised, $203.76 realised by the April
/// sale at its average cost), AAPL $923.775 (nothing sold), and NVDA $184.20,
/// sold out, so the page lists it as a closed position whose realised gain is
/// in the totals.
#[test]
fn sample_journal_unrealised_plus_realised_is_hledgers_gain() {
    let journal = lots::apply_journal(&common::fixture_journal());
    let report = report(&journal, &whole_book("2026-07-08"));
    let total = |symbol: &str| {
        let holding = report
            .holdings
            .iter()
            .find(|h| h.symbol == symbol)
            .expect("held");
        holding
            .gain
            .expect("gain")
            .add(holding.realised.expect("realised"))
            .expect("sum")
            .normalized()
    };
    assert_eq!(total("VTI"), Dec::new(79315, 2));
    assert_eq!(total("AAPL"), Dec::new(923_775, 3));
    let closed: Vec<(&str, Option<Dec>)> = report
        .closed
        .iter()
        .map(|c| (c.symbol.as_str(), c.realised.map(Dec::normalized)))
        .collect();
    assert_eq!(closed, vec![("NVDA", Some(Dec::new(18420, 2)))]);
    // The totals' realised gain counts the closed position too.
    assert_eq!(
        report.totals.realised.map(Dec::normalized),
        Some(Dec::new(38796, 2))
    );
}
