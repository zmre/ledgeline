//! Home's Insights panel under a commodity choice ([`ledgeline_core::view::shown`]
//! and [`ledgeline_core::view::cash::cash_balances_view_shown`]), against
//! hledger 2.0.99 on `fixtures/conversions/multi-currency.journal`.
//!
//! The Activity figures are flows, so each is checked against hledger's
//! `--value=then`; the Balances view holds balances, checked against `-X` at
//! the as-of date.

mod common;

use common::fixtures_dir;
use ledgeline_core::decimal::Dec;
use ledgeline_core::model::{Commodity, Journal};
use ledgeline_core::parse_journal;
use ledgeline_core::reports::{
    CommodityFilter, Conversion, InsightsOpts, Money, ReportError, ReportPrices, ShowIn,
    insights_converted,
};
use ledgeline_core::view::Classes;
use ledgeline_core::view::cash::{cash_balances_view, cash_balances_view_shown};
use ledgeline_core::view::filter::{JournalFilter, display_order};
use ledgeline_core::view::series::{
    ChartMode, ChartSpec, JournalView, SignTable, chart, sign_table, summary,
};
use ledgeline_core::view::shown::{ShownInsights, shown_insights};
use ledgeline_core::view::wire::DeclaredStyles;
use serde_json::{Value, json};

const FIXTURE: &str = "conversions/multi-currency.journal";

struct Books {
    journal: Journal,
    classes: Classes,
    signs: SignTable,
    declared: DeclaredStyles,
    money: Money,
    prices: ReportPrices,
    order: Vec<u32>,
}

impl Books {
    fn load(rel: &str) -> Self {
        let path = fixtures_dir().join(rel);
        let text = std::fs::read_to_string(&path).expect("fixture readable");
        Self::parse(&text, &path.to_string_lossy())
    }

    fn parse(text: &str, name: &str) -> Self {
        let journal = parse_journal(text, name).expect("journal parses");
        let classes = Classes::of(&journal);
        let signs = sign_table(&journal, &classes);
        let declared = DeclaredStyles::of(&journal);
        let money = Money::with_rates(&journal);
        let prices = ReportPrices::of(&journal).expect("prices");
        let order = display_order(&journal);
        Self {
            journal,
            classes,
            signs,
            declared,
            money,
            prices,
            order,
        }
    }

    fn view(&self) -> JournalView<'_> {
        JournalView {
            journal: &self.journal,
            classes: &self.classes,
            signs: &self.signs,
            declared: &self.declared,
            money: &self.money,
            shown: None,
        }
    }

    /// Every transaction, as the unfiltered journal page shows them.
    fn shown(&self, filter: &JournalFilter, conversion: &Conversion) -> ShownInsights {
        self.try_shown(filter, conversion).expect("shown")
    }

    fn try_shown(
        &self,
        filter: &JournalFilter,
        conversion: &Conversion,
    ) -> Result<ShownInsights, ReportError> {
        shown_insights(self.view(), &self.order, filter, &self.prices, conversion)
    }

    /// The summary under `conversion`, as JSON, led by what it is shown in.
    fn summary(&self, filter: &JournalFilter, conversion: &Conversion) -> Value {
        let shown = self.shown(filter, conversion);
        let figures = summary(shown.view(self.view()), &self.order, filter);
        let figures = match &shown.shown_in {
            Some(lead) => figures.led_by(&lead.0),
            None => figures,
        };
        serde_json::to_value(figures).expect("summary serializes")
    }
}

fn c(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

fn in_(symbol: &str) -> Conversion {
    Conversion {
        show_in: ShowIn::In(c(symbol)),
        ..Conversion::default()
    }
}

fn at_cost() -> Conversion {
    Conversion {
        at_cost: true,
        ..Conversion::default()
    }
}

fn everything() -> JournalFilter {
    JournalFilter::default()
}

/// A wire decimal (`{m, p}`), exactly.
fn dec(value: &Value) -> Dec {
    let mantissa: i128 = value["m"]
        .as_str()
        .expect("mantissa")
        .parse()
        .expect("number");
    let places = u32::try_from(value["p"].as_u64().expect("places")).expect("places fit");
    Dec::new(mantissa, places)
}

fn d(text: &str) -> Dec {
    Dec::parse(text, '.').expect("decimal")
}

/// The summary's entry for `commodity`.
fn entry<'a>(summary: &'a Value, commodity: &str) -> &'a Value {
    summary["perCommodity"]
        .as_array()
        .expect("perCommodity")
        .iter()
        .find(|entry| entry["commodity"] == commodity)
        .unwrap_or_else(|| panic!("no {commodity} entry in {summary}"))
}

#[test]
fn as_recorded_is_the_view_it_always_was() {
    for rel in [FIXTURE, "sample.journal"] {
        let books = Books::load(rel);
        for filter in [
            everything(),
            JournalFilter::new(None, None, ["expenses".to_string()], "", "2026-01-01")
                .expect("a filter with no search"),
        ] {
            let shown = books.shown(&filter, &Conversion::default());
            assert!(shown.amounts.is_none(), "{rel}: nothing to convert");
            assert!(shown.meta.unpriced.is_empty(), "{rel}");
            let plain = summary(books.view(), &books.order, &filter);
            let read = summary(shown.view(books.view()), &books.order, &filter);
            assert_eq!(
                serde_json::to_value(&read).expect("json"),
                serde_json::to_value(&plain).expect("json"),
                "{rel}"
            );
            // The block lists what the summary lists, in the same order.
            let present: Vec<&str> = shown
                .commodities
                .present
                .iter()
                .map(|commodity| commodity.0.as_str())
                .collect();
            assert_eq!(present, plain.commodities(), "{rel}");
        }
    }
}

#[test]
fn shown_in_rupees_values_each_posting_at_its_date() {
    // hledger -f fixtures/conversions/multi-currency.journal is --value=then,₹
    //   --infer-market-prices
    //   Revenues 500 POINTS, ₹450,000.00; Expenses ₹13,875.88;
    //   Net: 500 POINTS, ₹436,124.12
    let books = Books::load(FIXTURE);
    let summary = books.summary(&everything(), &in_("₹"));
    assert_eq!(summary["primary"], "₹");
    let rupees = entry(&summary, "₹");
    assert_eq!(dec(&rupees["income"]), d("450000"));
    assert_eq!(dec(&rupees["expenses"]), d("13875.88"));
    assert_eq!(dec(&rupees["net"]), d("436124.12"));
    assert_eq!(summary["visibleNet"][0]["commodity"], "₹");
    // POINTS has no price: it stays itself, and is named.
    assert_eq!(dec(&entry(&summary, "POINTS")["income"]), d("500"));
    let shown = books.shown(&everything(), &in_("₹"));
    assert_eq!(shown.meta.unpriced, [c("POINTS")]);
    assert_eq!(shown.shown_in, Some(c("₹")));
    // The figures display as rupees are written, not in a rate's decimals.
    assert_eq!(rupees["style"]["precision"], 2);
}

#[test]
fn the_pie_in_rupees_draws_every_expense() {
    // hledger -f fixtures/conversions/multi-currency.journal bal type:X
    //   --value=then,₹ --infer-market-prices
    //   ₹6,500.00 food, ₹7,304.00 travel, ₹71.88 ai
    let books = Books::load(FIXTURE);
    let filter = everything();
    let shown = books.shown(&filter, &in_("₹"));
    let spec = ChartSpec {
        depth: 2,
        commodity: "₹".to_string(),
        category: Some(ledgeline_core::reports::RootCategory::Expense),
        max: 6,
    };
    let pie = serde_json::to_value(chart(
        shown.view(books.view()),
        &books.order,
        &filter,
        &spec,
        ChartMode::Pie,
    ))
    .expect("json");
    let slices: Vec<(&str, &str)> = pie["pie"]
        .as_array()
        .expect("pie")
        .iter()
        .map(|slice| {
            (
                slice["account"].as_str().expect("account"),
                slice["formatted"].as_str().expect("formatted"),
            )
        })
        .collect();
    assert_eq!(
        slices,
        [
            ("expenses:travel", "₹7,304.00"),
            ("expenses:food", "₹6,500.00"),
            ("expenses:ai", "₹71.88"),
        ]
    );
}

#[test]
fn income_keeps_its_sign_in_a_commodity_with_no_income_of_its_own() {
    // hledger -f fixtures/conversions/multi-currency.journal is --value=then,€
    //   --infer-market-prices
    //   Revenues 500 POINTS, €4,974.30; Expenses €151.98
    // No income is recorded in euros, so the euro's own sign convention is
    // hledger's: the salary's sign comes from the rupees it was paid in.
    let books = Books::load(FIXTURE);
    let summary = books.summary(&everything(), &in_("€"));
    let euros = entry(&summary, "€");
    let cents = |value: &Value| dec(value).rounded(2).expect("rounds");
    assert_eq!(cents(&euros["income"]), d("4974.30"));
    assert_eq!(cents(&euros["expenses"]), d("151.98"));
}

#[test]
fn at_cost_takes_each_amount_at_its_cost() {
    // hledger -f fixtures/conversions/multi-currency.journal is -B
    //   Expenses $88.86, ₹6,500.00
    let books = Books::load(FIXTURE);
    let summary = books.summary(&everything(), &at_cost());
    assert_eq!(dec(&entry(&summary, "$")["expenses"]), d("88.86"));
    assert_eq!(dec(&entry(&summary, "₹")["expenses"]), d("6500"));
    // Every token had a cost, and so did the euros spent on dinner; the euros
    // that bought SAP are still euros, as an asset.
    assert!(
        summary["perCommodity"]
            .as_array()
            .expect("perCommodity")
            .iter()
            .all(|entry| entry["commodity"] != "TOK"),
        "{summary}"
    );
    assert_eq!(dec(&entry(&summary, "€")["expenses"]), Dec::zero());
}

#[test]
fn a_filter_keeps_only_its_commodities() {
    let books = Books::load(FIXTURE);
    let only_euros = Conversion {
        filter: CommodityFilter::Only([c("€")].into()),
        ..Conversion::default()
    };
    let summary = books.summary(&everything(), &only_euros);
    assert_eq!(summary["commodities"], json!(["€"]));
    assert_eq!(dec(&entry(&summary, "€")["expenses"]), d("80"));
    // The block still lists everything, so the filter can be widened again.
    let shown = books.shown(&everything(), &only_euros);
    assert!(shown.commodities.present.len() > 1);
}

#[test]
fn the_account_selection_bounds_what_is_converted_and_named() {
    // Expenses alone hold no reward points, so none are left unpriced.
    let books = Books::load(FIXTURE);
    let expenses = JournalFilter::new(None, None, ["expenses".to_string()], "", "2026-01-01")
        .expect("a filter with no search");
    let shown = books.shown(&expenses, &in_("₹"));
    assert!(shown.meta.unpriced.is_empty(), "{:?}", shown.meta.unpriced);
    assert!(!shown.commodities.present.contains(&c("POINTS")));
    let summary = books.summary(&expenses, &in_("₹"));
    assert_eq!(summary["commodities"], json!(["₹"]));
    assert_eq!(dec(&entry(&summary, "₹")["expenses"]), d("13875.88"));
}

#[test]
fn a_target_nothing_converts_into_is_refused() {
    let books = Books::load(FIXTURE);
    let err = books
        .try_shown(&everything(), &in_("GBP"))
        .expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

#[test]
fn balances_as_recorded_are_the_view_they_always_were() {
    for rel in [FIXTURE, "sample.journal"] {
        let books = Books::load(rel);
        let plain = cash_balances_view(&books.journal, &books.classes, "2026-06-30");
        let shown = cash_balances_view_shown(
            &books.journal,
            &books.classes,
            "2026-06-30",
            &books.prices,
            &Conversion::default(),
        )
        .expect("shown");
        assert_eq!(
            serde_json::to_value(&shown.view).expect("json"),
            serde_json::to_value(&plain).expect("json"),
            "{rel}"
        );
        assert!(shown.meta.unpriced.is_empty(), "{rel}");
    }
}

/// The rows of `view`'s summary in `commodity`, `(account, qty)`.
fn rows(view: &Value, commodity: &str, list: &str) -> Vec<(String, Dec)> {
    let summary = view["summaries"]
        .as_array()
        .expect("summaries")
        .iter()
        .find(|summary| summary["commodity"] == commodity)
        .unwrap_or_else(|| panic!("no {commodity} summary in {view}"));
    summary[list]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            (
                row["account"].as_str().expect("account").to_string(),
                dec(&row["qty"]),
            )
        })
        .collect()
}

#[test]
fn balances_in_rupees_are_valued_at_their_date() {
    // hledger -f fixtures/conversions/multi-currency.journal bal type:CL -X ₹
    //   --infer-market-prices -e 2026-07-01 -E
    //   ₹943,500.00 hdfc, ₹61,296.90 chase, ₹61,710.00 cash:eur, 0 card
    let books = Books::load(FIXTURE);
    let shown = cash_balances_view_shown(
        &books.journal,
        &books.classes,
        "2026-06-30",
        &books.prices,
        &in_("₹"),
    )
    .expect("shown");
    let view = serde_json::to_value(&shown.view).expect("json");
    assert_eq!(view["commodities"], json!(["₹"]));
    assert_eq!(
        rows(&view, "₹", "cash"),
        [
            ("assets:bank:hdfc".to_string(), d("943500")),
            ("assets:cash:eur".to_string(), d("61710")),
            ("assets:bank:chase".to_string(), d("61296.90")),
        ]
    );
    // The card nets to zero, and keeps its row.
    assert_eq!(
        rows(&view, "₹", "liabilities"),
        [("liabilities:card".to_string(), Dec::zero())]
    );
    assert_eq!(dec(&view["summaries"][0]["totalCash"]), d("1066506.90"));
    assert!(shown.meta.unpriced.is_empty());
    assert!(shown.commodities.show_in.contains(&c("₹")));
}

#[test]
fn balances_at_cost_take_each_amount_at_its_cost() {
    // hledger -f fixtures/conversions/multi-currency.journal bal type:CL -B
    //   -e 2026-07-01 -E
    //   ₹943,500.00 hdfc, $721.14 chase, $1,090.00 + €-340.00 cash:eur
    let books = Books::load(FIXTURE);
    let shown = cash_balances_view_shown(
        &books.journal,
        &books.classes,
        "2026-06-30",
        &books.prices,
        &at_cost(),
    )
    .expect("shown");
    let view = serde_json::to_value(&shown.view).expect("json");
    assert_eq!(
        rows(&view, "$", "cash"),
        [
            ("assets:cash:eur".to_string(), d("1090")),
            ("assets:bank:chase".to_string(), d("721.14")),
        ]
    );
    assert_eq!(
        rows(&view, "€", "cash"),
        [("assets:cash:eur".to_string(), d("-340"))]
    );
}

#[test]
fn balances_refuse_a_target_nothing_converts_into() {
    let books = Books::load(FIXTURE);
    let err = cash_balances_view_shown(
        &books.journal,
        &books.classes,
        "2026-06-30",
        &books.prices,
        &in_("GBP"),
    )
    .expect_err("refused");
    assert!(matches!(err, ReportError::Unconvertible(target) if target == c("GBP")));
}

#[test]
fn the_quoted_figures_are_still_what_hledger_prints() {
    const CHECK: &str = "LEDGELINE_HLEDGER_CONVERSION_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let figures: &[(&[&str], &[&str])] = &[
        (
            &["is", "--value=then,₹", "--infer-market-prices"],
            &[
                "500 POINTS, ₹450,000.00",
                "₹13,875.88",
                "500 POINTS, ₹436,124.12",
            ],
        ),
        (
            &["bal", "type:X", "--value=then,₹", "--infer-market-prices"],
            &[
                "₹6,500.00 expenses:food",
                "₹7,304.00 expenses:travel",
                "₹71.88 expenses:ai",
            ],
        ),
        (
            &["is", "--value=then,€", "--infer-market-prices"],
            &["500 POINTS, €4,974.30", "€151.98"],
        ),
        (&["is", "-B"], &["$88.86, ₹6,500.00"]),
        (
            &[
                "bal",
                "type:CL",
                "-X",
                "₹",
                "--infer-market-prices",
                "-e",
                "2026-07-01",
                "-E",
            ],
            &[
                "₹943,500.00 assets:bank:hdfc",
                "₹61,296.90 assets:bank:chase",
                "₹61,710.00 assets:cash:eur",
                "0 liabilities:card",
                "₹1,066,506.90",
            ],
        ),
        (
            &["bal", "type:CL", "-B", "-e", "2026-07-01", "-E"],
            &["$721.14 assets:bank:chase", "€-340.00 assets:cash:eur"],
        ),
    ];
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let file = fixtures_dir().join(FIXTURE);
    let squeeze = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (args, expected) in figures {
        let mut command = std::process::Command::new(&hledger);
        command.arg("-f").arg(&file).args(*args);
        if std::env::var_os("LC_ALL").is_none() && std::env::var_os("LANG").is_none() {
            command.env("LC_ALL", "C.UTF-8");
        }
        let output = command.output().expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = String::from_utf8(output.stdout).expect("UTF-8 output");
        let lines: Vec<String> = printed.lines().map(squeeze).collect();
        for figure in *expected {
            let figure = squeeze(figure);
            assert!(
                lines.iter().any(|line| line.contains(&figure)),
                "hledger {} no longer prints {figure:?}:\n{printed}",
                args.join(" ")
            );
        }
    }
}

/// The panel leads with the commodity most income and expenses are in, not
/// the one most postings use: this rupee book moves dollars between its own
/// accounts more often than it earns or spends anything else, and its
/// Activity figures (₹450,000.00 earned, `hledger -f
/// fixtures/conversions/multi-currency.journal bal type:R -N`) are rupees.
#[test]
fn the_panel_leads_with_what_income_and_expenses_are_in() {
    let books = Books::load(FIXTURE);
    let figures =
        serde_json::to_value(summary(books.view(), &books.order, &everything())).expect("json");
    assert_eq!(figures["primary"], json!("₹"));
}

impl Books {
    /// The panel's summary of every transaction, as recorded, as JSON.
    fn recorded(&self) -> Value {
        serde_json::to_value(summary(self.view(), &self.order, &everything())).expect("json")
    }

    /// What the Insights dashboard over January 2026 draws in, as recorded.
    fn insights_base(&self) -> String {
        insights_converted(
            &self.journal,
            &self.journal.transactions,
            &self.prices,
            &Conversion::default(),
            &InsightsOpts {
                start: "2026-01-01",
                end: "2026-01-31",
                cost_exclude: &[],
                change_min: Dec::zero(),
            },
        )
        .expect("insights")
        .report
        .base
    }
}

/// A rupee book that spends AI tokens (`1000 TOK @ ₹0.25`) more often than it
/// earns or spends rupees. Tokens are no money, so the panel leads with
/// rupees, as the Insights dashboard draws in them; the visible net and the
/// commodity list still lead with the most used.
#[test]
fn the_panel_leads_with_money_never_with_tokens_spent_more_often() {
    let ai: String = (11..17)
        .map(|day| {
            format!("2026-01-{day} ai\n    expenses:ai    1000 TOK @ ₹0.25\n    assets:bank\n\n")
        })
        .collect();
    let text = format!(
        "\
account assets:bank       ; type: C
account income:salary     ; type: R
account expenses:food     ; type: X
account expenses:ai       ; type: X
account equity:opening    ; type: E

2026-01-01 opening
    assets:bank        ₹100,000.00
    equity:opening

2026-01-05 salary
    assets:bank        ₹50,000.00
    income:salary

2026-01-06 groceries
    expenses:food      ₹2,000.00
    assets:bank

{ai}"
    );
    let books = Books::parse(&text, "tokens.journal");
    let figures = books.recorded();
    assert_eq!(figures["primary"], json!("₹"));
    assert_eq!(books.insights_base(), "₹");
    assert_eq!(figures["commodities"], json!(["₹", "TOK"]));
    assert_eq!(figures["visibleNet"][0]["commodity"], json!("₹"));
}

/// The panel counts the income and expense ACCOUNTS that hold each money, as
/// the Insights dashboard does, not their postings: five rupee meals in one
/// account lose to dollars in two.
#[test]
fn the_panel_counts_accounts_holding_money_as_insights_does() {
    let meals: String = (20..25)
        .map(|day| format!("2026-01-{day} meal\n    expenses:food    ₹500.00\n    assets:inr\n\n"))
        .collect();
    let text = format!(
        "\
account assets:inr        ; type: C
account assets:usd        ; type: C
account expenses:food     ; type: X
account expenses:travel   ; type: X
account expenses:fees     ; type: X

2026-01-20 flight
    expenses:travel    $400.00
    assets:usd

2026-01-21 fee
    expenses:fees      $5.00
    assets:usd

{meals}"
    );
    let books = Books::parse(&text, "accounts.journal");
    let figures = books.recorded();
    assert_eq!(figures["primary"], json!("$"));
    assert_eq!(books.insights_base(), "$");
    // Rupees are still the most used, so the list and the net lead with them.
    assert_eq!(figures["commodities"], json!(["₹", "$"]));
    assert_eq!(figures["visibleNet"][0]["commodity"], json!("₹"));
}

/// With no money earned or spent at all, the panel leads with the most used
/// commodity, as the Insights dashboard draws in the one most amounts are in.
#[test]
fn with_no_money_earned_or_spent_the_panel_leads_with_the_most_used() {
    let moves: String = (20..24)
        .map(|day| format!("2026-01-{day} save\n    assets:savings    $10.00\n    assets:bank\n\n"))
        .collect();
    let text = format!(
        "\
account assets:bank       ; type: C
account assets:savings    ; type: C
account liabilities:ai    ; type: L
account expenses:ai       ; type: X

2026-01-25 ai
    expenses:ai        1000 TOK
    liabilities:ai

2026-01-26 ai
    expenses:ai        2000 TOK
    liabilities:ai

{moves}"
    );
    let books = Books::parse(&text, "no-money.journal");
    assert_eq!(books.recorded()["primary"], json!("$"));
    assert_eq!(books.insights_base(), "$");
}
