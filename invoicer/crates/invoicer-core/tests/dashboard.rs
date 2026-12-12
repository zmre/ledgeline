//! The receivables dashboard on the fixtures, read in place
//! through the public API (nothing is written), on the e2e suite's date.

use invoicer_core::books::Basis;
use invoicer_core::doc::Money;
use invoicer_core::index::DocumentIndex;
use invoicer_core::receivables::receivables;
use invoicer_core::reconcile::BookStates;
use invoicer_core::settings::Settings;
use invoicer_core::views::dashboard::{Dashboard, DashboardOptions, dashboard, recognition_view};
use invoicer_core::views::{Aged, ListQuery, ListStatus, list};
use ledgeline_core::Dec;
use ledgeline_core::accrual::ops::{Books, Loaded};
use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::accrual::{AccrualRole, AccrualRoles};
use ledgeline_core::vault::LocalVault;
use std::path::PathBuf;

/// The e2e suite's fixed date (`FIXED_NOW`).
const TODAY: &str = "2026-11-17";

fn on(name: &str, today: &str, options: Option<DashboardOptions>) -> Dashboard {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
        .canonicalize()
        .expect("fixture exists");
    let loaded = Books::open(&dir.join("books.journal"))
        .expect("opens")
        .load()
        .expect("loads");
    let vault = LocalVault::new(&dir);
    let settings = Settings::read(&vault).expect("settings");
    let options = options.unwrap_or_else(|| DashboardOptions::of(&settings));
    let index = DocumentIndex::open(&vault, settings, Money::of_journal(loaded.journal()));
    let states = BookStates::build(loaded.journal(), Basis::of(&loaded), Default::default());
    let recognition = loaded
        .recognition_exists()
        .then(|| recognition_view(&loaded.due(today), today));
    dashboard(&index, &states, recognition, today, &options)
}

fn texts(d: &Dashboard) -> Vec<(String, String, usize)> {
    d.commodities[0]
        .buckets
        .iter()
        .map(|b| (b.key.clone(), b.text.clone(), b.count))
        .collect()
}

fn row(key: &str, text: &str, count: usize) -> (String, String, usize) {
    (key.to_string(), text.to_string(), count)
}

#[test]
fn the_accrual_dashboard() {
    let d = on("accrual", TODAY, None);
    assert_eq!(d.basis, Basis::Accrual);
    assert_eq!(d.invoices, 8);
    assert_eq!(d.commodities.len(), 1);
    let usd = &d.commodities[0];
    assert_eq!(usd.commodity, "$");
    assert_eq!(
        (usd.outstanding.text.as_str(), usd.outstanding.count),
        ("$22,850.00", 7)
    );
    assert_eq!(
        (usd.overdue.text.as_str(), usd.overdue.count),
        ("$12,700.00", 5)
    );
    assert_eq!(
        (usd.not_due.text.as_str(), usd.not_due.count),
        ("$10,150.00", 2)
    );
    // Receivables booked in the journal alone (no invoice file) count, as
    // in Ledgeline; the SPA says so beside the bar.
    assert_eq!(
        (usd.unfiled.text.as_str(), usd.unfiled.count),
        ("$11,300.00", 4)
    );
    assert_eq!(
        usd.scale.text, "$22,850",
        "above $10,000 the scale is the total"
    );
    assert_eq!(
        texts(&d),
        [
            row("current", "$10,150.00", 2),
            row("1-30", "$7,000.00", 2),
            row("31-60", "$1,500.00", 1),
            row("61-90", "$1,200.00", 1),
            row("91+", "$3,000.00", 1),
        ]
    );
    let oldest = usd.oldest_overdue.as_ref().expect("something is overdue");
    assert_eq!(
        (
            oldest.number.as_deref(),
            oldest.customer.as_deref(),
            oldest.due.as_str()
        ),
        (Some("2001"), Some("Tailspin"), "2026-07-15")
    );
    assert_eq!(oldest.days_past_due, 125);
    let dso = usd.dso.as_ref().expect("billed in the window");
    assert_eq!((dso.value.as_deref(), dso.days), (Some("58.9"), 90));
    assert_eq!(
        (
            d.average_days_to_pay.invoices,
            d.average_days_to_pay.average.as_deref()
        ),
        (3, Some("25.3"))
    );
    assert_eq!(
        (d.drafts.count, d.drafts.totals[0].text.as_str()),
        (1, "$13,600.00")
    );
    let recognition = d.recognition.expect("the fixture has schedules");
    assert_eq!(
        (
            recognition.due,
            recognition.closed,
            recognition.earliest.as_deref()
        ),
        (10, 1, Some("2026-11-01"))
    );
}

#[test]
fn the_cash_dashboard() {
    let d = on("cash", TODAY, None);
    assert_eq!(d.basis, Basis::Cash);
    assert_eq!(d.invoices, 7);
    let usd = &d.commodities[0];
    assert_eq!(
        (usd.outstanding.text.as_str(), usd.outstanding.count),
        ("$9,700.00", 3)
    );
    assert_eq!(usd.overdue.count, 0);
    assert_eq!(usd.unfiled.count, 0, "cash books owe by the markdown");
    assert_eq!(usd.scale.text, "$10,000", "the scale's minimum");
    assert!(usd.oldest_overdue.is_none());
    assert_eq!(
        usd.dso.as_ref().and_then(|d| d.value.as_deref()),
        Some("48.0")
    );
    assert_eq!(
        (
            d.average_days_to_pay.invoices,
            d.average_days_to_pay.average.as_deref()
        ),
        (2, Some("10.5"))
    );
    assert_eq!(
        (d.drafts.count, d.drafts.totals[0].text.as_str()),
        (1, "$3,200.00")
    );
    assert_eq!(d.recognition, None, "no recognition file");
}

#[test]
fn bucket_edges_and_the_dso_window_follow_the_options() {
    let options = DashboardOptions {
        aging_edges: vec![45],
        dso_days: 30,
        ..DashboardOptions::of(&Settings::default())
    };
    let d = on("accrual", TODAY, Some(options));
    assert_eq!(d.aging_buckets, [45]);
    assert_eq!(d.dso_days, 30);
    assert_eq!(
        texts(&d),
        [
            row("current", "$10,150.00", 2),
            row("1-45", "$8,500.00", 3),
            row("46+", "$4,200.00", 2),
        ]
    );
    assert_eq!(d.commodities[0].dso.as_ref().map(|d| d.days), Some(30));
}

#[test]
fn a_later_today_ages_everything() {
    // A year on, with nothing paid, everything sent is 91+ and nothing is current.
    let d = on("accrual", "2027-11-17", None);
    let buckets = texts(&d);
    assert_eq!(buckets[0], row("current", "$0.00", 0));
    assert_eq!(buckets[4].1, d.commodities[0].outstanding.text);
}

fn with_paid_days(days: u32) -> Option<DashboardOptions> {
    Some(DashboardOptions {
        paid_days: days,
        ..DashboardOptions::of(&Settings::default())
    })
}

fn paid(d: &Dashboard) -> (String, String, String, usize) {
    let usd = &d.paid.commodities[0];
    (
        d.paid.from.clone(),
        d.paid.to.clone(),
        usd.text.clone(),
        usd.count,
    )
}

#[test]
fn paid_in_the_last_n_days_counts_money_received_by_its_date() {
    // Accrual: 102 paid in full on 2026-10-20 ($2,900) and $1,000 of 107 on
    // 2026-11-05; payments only (credits and voids are not money in).
    let d = on("accrual", TODAY, None);
    assert_eq!(d.paid_window_days, 30);
    assert_eq!(d.paid.days, 30);
    assert_eq!(
        paid(&d),
        ("2026-10-19".into(), TODAY.into(), "$3,900.00".into(), 2)
    );
    assert_eq!(d.paid.commodities[0].unfiled, 0);
    // A year takes in 101 and 104 as well.
    let d = on("accrual", TODAY, with_paid_days(365));
    assert_eq!(
        paid(&d),
        ("2025-11-18".into(), TODAY.into(), "$16,250.00".into(), 4)
    );
    // A week: nothing came in.
    let d = on("accrual", TODAY, with_paid_days(7));
    assert!(d.paid.commodities.is_empty(), "{:?}", d.paid);
    assert_eq!(d.paid.from, "2026-11-11");
}

#[test]
fn cash_books_count_the_payments_applied_to_an_invoice() {
    // 201's Stripe payout ($3,000 of income, a $90 fee kept apart), 202's
    // $500 wire and 206's $5,000 deposit.
    let d = on("cash", TODAY, None);
    assert_eq!(
        paid(&d),
        ("2026-10-19".into(), TODAY.into(), "$8,500.00".into(), 3)
    );
}

fn recent(d: &Dashboard) -> Vec<(String, String, String, String)> {
    d.recent
        .iter()
        .map(|r| {
            (
                r.number.clone().unwrap_or_default(),
                r.updated.clone(),
                serde_json::to_value(r.event)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default(),
                r.status.clone(),
            )
        })
        .collect()
}

fn r(number: &str, updated: &str, event: &str, status: &str) -> (String, String, String, String) {
    (number.into(), updated.into(), event.into(), status.into())
}

#[test]
fn recently_updated_is_latest_event_first() {
    // The six latest of seven. A file saved after TODAY doesn't count, and
    // these fixtures were made after it (2026-11-19 on), so any checkout's
    // file times are later: the dates the invoices and the books hold
    // decide. (The router's golden sets file times to test the edited
    // event.)
    let d = on("cash", TODAY, None);
    assert_eq!(
        recent(&d),
        [
            r("204", "2026-11-17", "dated", "draft"),
            r("207", "2026-11-16", "sent", "open"),
            r("202", "2026-11-12", "paid", "open"),
            r("206", "2026-11-08", "paid", "paid"),
            r("205", "2026-11-06", "voided", "void"),
            r("203", "2026-11-05", "sent", "open"),
        ]
    );
    let d = on("accrual", TODAY, None);
    assert_eq!(d.recent.len(), 6, "at most six");
    assert_eq!(
        recent(&d)[..4],
        [
            r("108", "2026-11-17", "dated", "draft"),
            r("105", "2026-11-10", "sent", "open"),
            r("107", "2026-11-05", "paid", "overdue"),
            r("102", "2026-10-20", "paid", "paid"),
        ]
    );
    let first = &d.recent[0];
    assert_eq!(
        (first.customer.as_deref(), first.total.as_deref()),
        (Some("Customer X"), Some("$13,600.00"))
    );
}

/// Books read in place from `journal` with an empty books folder (no
/// invoice files), matched as `matching` says.
fn on_journal(journal: &str, today: &str, matching: Matching) -> (Dashboard, Loaded) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(journal)
        .canonicalize()
        .expect("fixture exists");
    let loaded = Books::open(&path).expect("opens").load().expect("loads");
    let folder = tempfile::tempdir().expect("tempdir");
    let vault = LocalVault::new(folder.path());
    let settings = Settings::read(&vault).expect("settings");
    let options = DashboardOptions::of(&settings);
    let index = DocumentIndex::open(&vault, settings, Money::of_journal(loaded.journal()));
    let states = BookStates::build(loaded.journal(), Basis::of(&loaded), matching);
    (dashboard(&index, &states, None, today, &options), loaded)
}

/// The receivable accounts' balance on `day`, straight from the postings.
fn receivable_balance(loaded: &Loaded, day: &str) -> Dec {
    let roles = AccrualRoles::of(loaded.journal());
    loaded
        .journal()
        .transactions
        .iter()
        .filter(|t| t.date.as_str() <= day)
        .flat_map(|t| &t.postings)
        .filter(|p| roles.role(&p.account.0) == Some(AccrualRole::Receivable))
        .flat_map(|p| &p.amounts)
        .fold(Dec::zero(), |sum, a| sum.add(a.quantity).expect("adds"))
}

const QB: &str = "receivables/qb-unlinked.journal";

/// QuickBooks books read with links only: every invoice is open and
/// overdue and every payment an unapplied credit, while the receivable
/// balance is zero and no invoice can be listed. The figures still say so:
/// the credits sit beside what is owed, the balance is zero, and every
/// figure is marked as not in the invoice list.
#[test]
fn links_only_reproduces_the_unlinked_books_and_still_balances() {
    let (d, loaded) = on_journal(QB, TODAY, Matching::Links);
    assert_eq!(d.basis, Basis::Accrual);
    assert_eq!(d.matching, "links");
    let usd = &d.commodities[0];
    assert_eq!(
        (usd.outstanding.text.as_str(), usd.outstanding.count),
        ("$3,170.40", 6)
    );
    assert_eq!(usd.overdue.count, 6);
    assert_eq!(usd.unfiled, usd.outstanding, "no invoice can be listed");
    assert_eq!(usd.unfiled_overdue, usd.overdue);
    assert_eq!(usd.unapplied.text, "$3,170.40");
    let balance = usd.balance.as_ref().expect("accrual");
    assert_eq!(balance.amount, Dec::zero());
    assert_eq!(receivable_balance(&loaded, TODAY), Dec::zero());
    assert_eq!(usd.oldest_overdue.as_ref().map(|o| o.listed), Some(false));
}

/// The same books by invoice tag (the default): oldest first per customer,
/// with the untagged payment queued by its payee and the refund using up
/// the overpayment's credit. Nothing is owed and nothing is a credit.
#[test]
fn by_invoice_tag_unlinked_books_are_settled() {
    let (d, loaded) = on_journal(QB, TODAY, Matching::default());
    assert_eq!(d.matching, "invoice-tag");
    for c in &d.commodities {
        assert_eq!(c.outstanding.count, 0, "{c:#?}");
        assert_eq!(c.unapplied.count, 0, "{c:#?}");
        assert_eq!(c.balance.as_ref().map(|b| b.amount), Some(Dec::zero()));
    }
    assert_eq!(receivable_balance(&loaded, TODAY), Dec::zero());
    // Mid-year: Birch's second invoice is open, partly by the prepayment
    // and the untagged payment; the balance is still hledger's.
    let (d, loaded) = on_journal(QB, "2026-06-10", Matching::default());
    let usd = &d.commodities[0];
    assert_eq!(
        (usd.outstanding.text.as_str(), usd.outstanding.count),
        ("$300.00", 1)
    );
    assert_eq!(usd.matched.fifo, 5, "settled oldest first: {usd:#?}");
    assert_eq!(
        usd.balance.as_ref().map(|b| b.amount),
        Some(receivable_balance(&loaded, "2026-06-10"))
    );
}

/// Whatever the matching and the day, what is owed less the unapplied
/// credit (plus what can't be itemised) is the receivable balance.
#[test]
fn net_is_the_receivable_balance_in_every_mode_on_every_day() {
    for (_, matching) in Matching::NAMES {
        for day in [
            "2026-01-05",
            "2026-01-31",
            "2026-02-03",
            "2026-02-26",
            "2026-03-21",
            "2026-04-15",
            "2026-04-20",
            "2026-06-10",
            TODAY,
        ] {
            let (d, loaded) = on_journal(QB, day, matching);
            let net = d
                .commodities
                .iter()
                .filter_map(|c| c.balance.as_ref())
                .fold(Dec::zero(), |sum, b| sum.add(b.amount).expect("adds"));
            assert_eq!(net, receivable_balance(&loaded, day), "{matching:?} {day}");
        }
    }
}

/// Opens `name` as an invoicer books folder: its index and book states.
fn folder(name: &str) -> (DocumentIndex, BookStates) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
        .canonicalize()
        .expect("fixture exists");
    let loaded = Books::open(&dir.join("books.journal"))
        .expect("opens")
        .load()
        .expect("loads");
    let vault = LocalVault::new(&dir);
    let settings = Settings::read(&vault).expect("settings");
    let index = DocumentIndex::open(&vault, settings, Money::of_journal(loaded.journal()));
    let states = BookStates::build(loaded.journal(), Basis::of(&loaded), Matching::default());
    (index, states)
}

/// The invoice list's rows for `query`, as paths.
fn listed(
    index: &DocumentIndex,
    states: &BookStates,
    query: &ListQuery,
    today: &str,
) -> Vec<String> {
    let mut out: Vec<String> = list(index, Some(states), &[], query, today)
        .into_iter()
        .map(|e| e.path.to_string())
        .collect();
    out.sort();
    out
}

/// Every dashboard figure that links to the invoice list counts exactly
/// the rows that list shows (its own filter, its commodity), and says how
/// much more it holds that the list can't show.
#[test]
fn each_figure_is_the_rows_of_the_list_it_links_to() {
    for name in ["accrual", "cash"] {
        for today in [TODAY, "2026-10-01", "2027-11-17"] {
            let (index, states) = folder(name);
            figures_are_their_lists(&index, &states, today, name);
        }
    }
}

/// [`each_figure_is_the_rows_of_the_list_it_links_to`] for one folder and
/// day.
fn figures_are_their_lists(index: &DocumentIndex, states: &BookStates, today: &str, name: &str) {
    let options = DashboardOptions::of(index.settings());
    let d = dashboard(index, states, None, today, &options);
    let view = receivables(index, states, today, options.dso_days);
    for c in &d.commodities {
        let query = |status: Option<ListStatus>, aged: Option<&str>| {
            let q = ListQuery {
                commodity: Some(c.commodity.clone()),
                aged: aged.map(|a| Aged::parse(a).expect("aged")),
                ..ListQuery::default()
            };
            status.map_or(q.clone(), |s| q.with_status(s))
        };
        let at = format!("{name} {today} {}", c.commodity);
        let rows = |q: &ListQuery| listed(index, states, q, today);
        // Outstanding and overdue.
        let open = rows(&query(Some(ListStatus::Open), None));
        assert_eq!(
            open.len(),
            c.outstanding.count - c.unfiled.count,
            "open {at}"
        );
        let mut expected: Vec<String> = view
            .open
            .iter()
            .filter(|i| i.commodity == c.commodity && i.listed)
            .filter_map(|i| i.path.as_ref().map(ToString::to_string))
            .collect();
        expected.sort();
        assert_eq!(open, expected, "open rows {at}");
        // The outstanding figure is the open items' sum, none dated later.
        let owed = view
            .open
            .iter()
            .filter(|i| i.commodity == c.commodity)
            .inspect(|i| assert!(i.date.as_str() <= today, "{i:?} after {at}"))
            .fold(Dec::zero(), |sum, i| sum.add(i.outstanding).expect("adds"));
        assert_eq!(owed, c.outstanding.amount, "outstanding {at}");
        let overdue = rows(&query(Some(ListStatus::Overdue), None));
        assert_eq!(
            overdue.len(),
            c.overdue.count - c.unfiled_overdue.count,
            "overdue {at}"
        );
        // Each bucket.
        for b in &c.buckets {
            let aged = rows(&query(None, Some(&b.key)));
            assert_eq!(aged.len(), b.count - b.unfiled.count, "{} {at}", b.key);
            let owed = view
                .open
                .iter()
                .filter(|i| i.commodity == c.commodity && i.listed)
                .filter(|i| aged.contains(&i.path.as_ref().expect("listed").to_string()))
                .fold(Dec::zero(), |sum, i| sum.add(i.outstanding).expect("adds"));
            assert_eq!(
                owed,
                b.amount.sub(b.unfiled.amount).expect("subs"),
                "{} amount {at}",
                b.key
            );
        }
    }
    // Paid in the window.
    for p in &d.paid.commodities {
        let q = ListQuery {
            paid_from: Some(d.paid.from.clone()),
            paid_to: Some(d.paid.to.clone()),
            commodity: Some(p.commodity.clone()),
            ..ListQuery::default()
        };
        let paid = listed(index, states, &q, today);
        assert_eq!(paid.len(), p.count - p.unfiled, "paid {name} {today}");
    }
}

/// The accrual fixture with a refund naming a paid invoice, an untagged
/// refund, and an invoice and a payment dated after the fixture's today
/// (the invoice's customer written in another case), in a temporary copy.
fn accrual_with_refunds_and_future_dates() -> (tempfile::TempDir, PathBuf) {
    fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).expect("mkdir");
        for entry in std::fs::read_dir(from).expect("read_dir") {
            let entry = entry.expect("entry");
            let target = to.join(entry.file_name());
            if entry.file_type().expect("type").is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).expect("copy");
            }
        }
    }
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/accrual")
        .canonicalize()
        .expect("fixture exists");
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("books");
    copy_dir(&from, &root);
    let journal = root.join("books.journal");
    let text = std::fs::read_to_string(&journal).expect("reads");
    std::fs::write(
        &journal,
        format!(
            "{text}
2026-11-12 Refund to Fabrikam  ; invoice: 102
    assets:accounts receivable  $400.00  ; customer: Fabrikam
    assets:bank:checking

2026-11-13 Refund to Contoso
    assets:accounts receivable  $100.00  ; customer: Contoso
    assets:bank:checking

2026-12-01 Contoso | Invoice 2005  ; invoice: 2005, due: 2026-12-31
    assets:accounts receivable  $700.00  ; customer: contoso
    revenue:consulting

2026-12-05 CONTOSO ACH 4
    assets:bank:checking        $50.00
    assets:accounts receivable  ; customer: Contoso
"
        ),
    )
    .expect("writes");
    (dir, journal)
}

/// Refunds and future dates keep every figure equal to its list, the net
/// equal to the receivable balance, and each customer's balance what its
/// open items owe as of the day: a refund reopens what it hands back, and
/// nothing dated later is owed yet.
#[test]
fn refunds_and_future_dates_keep_figures_lists_and_balances_equal() {
    let (_dir, journal) = accrual_with_refunds_and_future_dates();
    let session = invoicer_core::session::Session::open_local(&journal).expect("opens");
    let loaded = session.loaded().expect("loads");
    let customer = |today: &str, title: &str| -> (Vec<String>, Vec<String>) {
        let accounts = invoicer_core::views::account::customer_accounts(&session, today);
        let account = &accounts
            .iter()
            .find(|a| a.entry.title == title)
            .expect(title)
            .account;
        (
            account.balance.iter().map(|b| b.amount.clone()).collect(),
            account.credits.iter().map(|b| b.amount.clone()).collect(),
        )
    };
    for today in [
        "2026-11-11",
        TODAY,
        "2026-12-02",
        "2026-12-05",
        "2027-11-17",
    ] {
        figures_are_their_lists(session.index(), session.book_states(), today, "refunds");
        let options = DashboardOptions::of(session.index().settings());
        let d = dashboard(
            session.index(),
            session.book_states(),
            None,
            today,
            &options,
        );
        let net = d
            .commodities
            .iter()
            .filter_map(|c| c.balance.as_ref())
            .fold(Dec::zero(), |sum, b| sum.add(b.amount).expect("adds"));
        assert_eq!(net, receivable_balance(&loaded, today), "net {today}");
        // Every customer's balance is positive and adds up to no more than
        // what is outstanding.
        let accounts = invoicer_core::views::account::customer_accounts(&session, today);
        let owed = accounts
            .iter()
            .flat_map(|a| &a.account.balance)
            .inspect(|b| assert!(b.value > Dec::zero(), "{b:?} {today}"))
            .fold(Dec::zero(), |sum, b| sum.add(b.value).expect("adds"));
        let outstanding = d.commodities.iter().fold(Dec::zero(), |sum, c| {
            sum.add(c.outstanding.amount).expect("adds")
        });
        assert!(owed <= outstanding, "{owed:?} > {outstanding:?} on {today}");
    }
    // Fabrikam paid 102 in full; the refund naming it reopens $400 of that
    // invoice (its file, in the open list), not a second invoice 102.
    assert_eq!(customer("2026-11-11", "Fabrikam").0, Vec::<String>::new());
    assert_eq!(customer(TODAY, "Fabrikam").0, ["$400.00"]);
    let view = receivables(session.index(), session.book_states(), TODAY, 90);
    let fabrikam: Vec<(Option<&str>, bool, Dec)> = view
        .open
        .iter()
        .filter(|i| i.customer.as_deref() == Some("Fabrikam"))
        .map(|i| (i.number.as_deref(), i.listed, i.outstanding))
        .collect();
    assert_eq!(fabrikam, [(Some("102"), true, Dec::new(40_000, 2))]);
    let open = listed(
        session.index(),
        session.book_states(),
        &ListQuery::default().with_status(ListStatus::Open),
        TODAY,
    );
    assert!(
        open.iter().any(|p| p.contains("Fabrikam Invoice 102")),
        "{open:?}"
    );
    // Contoso: 107's $2,000 left, plus the untagged $100 refund reopening
    // the invoice it last paid; the December invoice (tagged `contoso`)
    // only once it is dated, and its payment only on its day.
    assert_eq!(customer(TODAY, "Contoso").0, ["$2,100.00"]);
    assert_eq!(customer("2026-12-02", "Contoso").0, ["$2,800.00"]);
    assert_eq!(customer("2026-12-05", "Contoso").0, ["$2,750.00"]);
    assert_eq!(customer("2026-12-05", "Contoso").1, Vec::<String>::new());
}
