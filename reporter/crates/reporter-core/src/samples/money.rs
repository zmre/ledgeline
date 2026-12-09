//! The money sample: Ledgeline's sample household and its side business,
//! Juniper Studio, extended so every business report has data.
//!
//! - `books.journal` is a **frozen copy** of the shared sample books'
//!   journal (`ledgeline-core/src/sample_books/books.journal`, kept here as
//!   `money-base.journal`), moved by whole months so its newest entries fall
//!   in today's month, as the sample books move. A copy, so a change to the
//!   shared sample never ripples into Reporter's samples (or the reverse).
//! - `studio.journal` is generated back from today: invoices tagged
//!   `invoice:` (some paid, some part paid, some long overdue, so aging has
//!   every bucket), bills tagged `bill:` with `vendor:` and `due:` (two
//!   contractors tagged `1099: yes`), product sales with sales tax and its
//!   monthly remittance, and a software subscription.
//! - `time.journal` and `time.timedot`: the studio's hours by client; hours
//!   before the last three weeks carry the `invoice:` they were billed on.
//! - `git.journal`: the studio's own product repository (for the standup).
//! - `money.journal` includes the books and the studio.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ledgeline_core::sample_books::shift_file;

use super::common::{Day, Rng, header, postings, usd};

const SALT: u64 = 0x5354_5544_494F; // "STUDIO"

/// The frozen copy of the sample books' journal.
const BASE: &str = include_str!("money-base.journal");

/// The day the copy was written as of (its newest transaction).
const BASE_DATE: &str = "2026-07-03";

/// How far back the studio's own entries start.
const DAYS: i64 = 160;

/// The hourly rate on the studio's invoices, in cents.
const RATE: i64 = 9_500;

/// Sales tax on products, in basis points (8.5%).
const SALES_TAX_BP: i64 = 850;

/// A customer and their time account.
const CUSTOMERS: [(&str, &str); 4] = [
    ("Bluebird Bakery", "bluebird-bakery"),
    ("Northwind Traders", "northwind-traders"),
    ("Harbor Dental", "harbor-dental"),
    ("Cedar & Pine Co.", "cedar-and-pine"),
];

/// The base journal moved into the month of `today`.
pub(crate) fn books_journal(today: &str) -> String {
    let months = month_number(today) - month_number(BASE_DATE);
    let note = format!(
        "; Reporter's money sample: a frozen copy of Ledgeline's sample books\n\
         ; (household and Juniper Studio), moved {months} months on so it ends in\n\
         ; the month of {today}. Invented data. The studio's newer invoices, bills\n\
         ; and sales are in studio.journal.\n;\n"
    );
    note + &shift_file("books.journal", BASE, months)
}

fn month_number(iso: &str) -> i64 {
    let year: i64 = iso[..4].parse().unwrap_or(0);
    let month: i64 = iso[5..7].parse().unwrap_or(1);
    year * 12 + month
}

pub(crate) fn money_journal(today: &str) -> String {
    header("The money books: the household and Juniper Studio.", today)
        + "\ninclude books.journal\ninclude studio.journal\n"
}

/// An invoice the studio sent.
struct Invoice {
    number: i64,
    day: Day,
    customer: usize,
    hours: i64,
    /// A brand kit sold with the work (taxed), in cents.
    product: Option<i64>,
    /// Paid how: `None` unpaid, `Some((day, cents))`.
    payments: Vec<(Day, i64)>,
}

impl Invoice {
    fn tax(&self) -> i64 {
        self.product.map_or(0, |p| p * SALES_TAX_BP / 10_000)
    }

    fn total(&self) -> i64 {
        self.hours * RATE + self.product.unwrap_or(0) + self.tax()
    }
}

/// The studio's invoices, oldest first: one every 8 to 16 days back from
/// two days ago. The one nearest 125 days old is left unpaid and the one
/// nearest 80 days part paid, so aging always has its late buckets.
fn invoices(today: &str) -> Vec<Invoice> {
    let end = Day::of(today);
    let mut days = Vec::new();
    let mut day = end.minus(2);
    while day.0 > end.0 - DAYS {
        days.push(day);
        day = day.minus(Rng::day(SALT, day.0).range(8, 16));
    }
    days.reverse();
    let nearest = |age: i64| {
        days.iter()
            .min_by_key(|d| (end.0 - d.0 - age).abs())
            .copied()
    };
    let (unpaid, part_paid) = (nearest(125), nearest(80));
    days.iter()
        .enumerate()
        .map(|(i, &day)| {
            let mut rng = Rng::day(SALT ^ 0x1A, day.0);
            let customer = rng.range(0, CUSTOMERS.len() as i64 - 1) as usize;
            let hours = rng.range(8, 40);
            let product = rng.chance(30).then(|| rng.range(3, 9) * 5_000);
            let mut invoice = Invoice {
                number: 1101 + i as i64,
                day,
                customer,
                hours,
                product,
                payments: Vec::new(),
            };
            let age = end.0 - day.0;
            let total = invoice.total();
            let paid_after = rng.range(10, 40);
            // The long-overdue one stays unpaid.
            if Some(day) == part_paid {
                invoice
                    .payments
                    .push((day.plus(paid_after.min(age - 1)), total / 2 / 100 * 100));
            } else if Some(day) != unpaid
                && age > paid_after
                && rng.chance(if age > 60 { 95 } else { 70 })
            {
                invoice.payments.push((day.plus(paid_after), total));
            }
            invoice
        })
        .collect()
}

/// A bill: vendor, account, number, day, due days, cents, paid after (days),
/// 1099 contractor.
struct Bill {
    vendor: &'static str,
    account: &'static str,
    number: String,
    day: Day,
    terms: i64,
    cents: i64,
    paid: Option<Day>,
    contractor: bool,
}

fn bills(today: &str) -> Vec<Bill> {
    let end = Day::of(today);
    let mut out = Vec::new();
    // Hosting on the 5th of each month; the bill from two months ago was
    // missed (overdue), the newest is current.
    let mut month_days: Vec<Day> = end
        .minus(DAYS)
        .through(end)
        .filter(|d| d.day_of_month() == 5)
        .collect();
    month_days.sort();
    let n = month_days.len();
    for (i, &day) in month_days.iter().enumerate() {
        let paid = if i + 1 == n || i + 3 == n {
            None
        } else {
            Some(day.plus(20))
        };
        out.push(Bill {
            vendor: "Cloudberry Hosting",
            account: "expenses:studio:hosting",
            number: format!("CH-{}", day.month().replace('-', "")),
            day,
            terms: 30,
            cents: 8_400,
            paid,
            contractor: false,
        });
    }
    // Riley Chen, a contractor, every three weeks or so; paid within two
    // weeks, except the newest and one a few weeks overdue.
    let mut day = end.minus(DAYS - 6);
    let mut number = 151;
    while day < end {
        let mut rng = Rng::day(SALT ^ 0xB1, day.0);
        let next = day.plus(rng.range(18, 26));
        let overdue = (25..=45).contains(&(end.0 - day.0));
        let paid = (next < end && !overdue).then(|| day.plus(rng.range(8, 14)));
        out.push(Bill {
            vendor: "Riley Chen",
            account: "expenses:contractors",
            number: format!("RC-0{number}"),
            day,
            terms: 15,
            cents: rng.range(6, 16) * 10_000,
            paid,
            contractor: true,
        });
        number += 1;
        day = next;
    }
    // Pixel Foundry, a contractor: one paid, one six weeks overdue.
    for (ago, paid) in [(120, Some(95)), (75, None)] {
        out.push(Bill {
            vendor: "Pixel Foundry",
            account: "expenses:contractors",
            number: format!("PF-{}", 300 + ago),
            day: end.minus(ago),
            terms: 30,
            cents: 185_000,
            paid: paid.map(|p| end.minus(p)),
            contractor: true,
        });
    }
    // Office equipment, paid; a font licence, not yet due.
    out.push(Bill {
        vendor: "Northgate Office Supply",
        account: "expenses:studio:equipment",
        number: "NG-88213".into(),
        day: end.minus(98),
        terms: 30,
        cents: 118_000,
        paid: Some(end.minus(80)),
        contractor: false,
    });
    out.push(Bill {
        vendor: "Inkwell Type Co.",
        account: "expenses:studio:software",
        number: "INK-2207".into(),
        day: end.minus(9),
        terms: 30,
        cents: 24_000,
        paid: None,
        contractor: false,
    });
    out
}

pub(crate) fn studio_journal(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(DAYS);
    let mut out = header(
        "Juniper Studio, recent months: invoices, bills, sales tax.",
        today,
    );
    out.push_str(
        "\naccount income:products              ; type: R\n\
         account liabilities:sales-tax         ; type: L\n\
         account expenses:studio               ; type: X\n\
         account expenses:studio:hosting\n\
         account expenses:studio:software\n\
         account expenses:studio:equipment\n",
    );

    // Every entry, keyed by day so the file is in date order.
    let mut entries: BTreeMap<(Day, u8, String), String> = BTreeMap::new();
    let mut tax_by_month: BTreeMap<String, i64> = BTreeMap::new();
    for invoice in invoices(today) {
        let (customer, _) = CUSTOMERS[invoice.customer];
        let mut text = format!(
            "{} {customer} | Invoice {n}  ; invoice: {n}, due: {}\n",
            invoice.day.iso(),
            invoice.day.plus(30).iso(),
            n = invoice.number
        );
        let mut rows = vec![(
            "assets:accounts receivable".to_string(),
            format!("{}  ; customer: {customer}", usd(invoice.total())),
        )];
        rows.push((
            "income:consulting".into(),
            format!(
                "{}  ; customer: {customer}, item: Design and development, hours: {}",
                usd(-invoice.hours * RATE),
                invoice.hours
            ),
        ));
        if let Some(product) = invoice.product {
            rows.push((
                "income:products".into(),
                format!("{}  ; customer: {customer}, item: Brand kit", usd(-product)),
            ));
            rows.push((
                "liabilities:sales-tax".into(),
                format!("{}  ; customer: {customer}", usd(-invoice.tax())),
            ));
            *tax_by_month.entry(invoice.day.month()).or_default() += invoice.tax();
        }
        postings(&mut text, &rows);
        entries.insert((invoice.day, 1, format!("inv{}", invoice.number)), text);
        for (k, (day, cents)) in invoice.payments.iter().enumerate() {
            let mut text = format!(
                "{} {customer} | Payment for invoice {n}  ; invoice: {n}\n",
                day.iso(),
                n = invoice.number
            );
            postings(
                &mut text,
                &[
                    ("assets:bank:checking".into(), usd(*cents)),
                    (
                        "assets:accounts receivable".into(),
                        format!("{}  ; customer: {customer}", usd(-cents)),
                    ),
                ],
            );
            entries.insert((*day, 2, format!("pay{}-{k}", invoice.number)), text);
        }
    }
    for bill in bills(today) {
        let flag = if bill.contractor { ", 1099: yes" } else { "" };
        let mut text = format!(
            "{} {v} | Bill {b}  ; bill: {b}, vendor: {v}, due: {}{flag}\n",
            bill.day.iso(),
            bill.day.plus(bill.terms).iso(),
            v = bill.vendor,
            b = bill.number
        );
        postings(
            &mut text,
            &[
                (bill.account.into(), usd(bill.cents)),
                ("liabilities:accounts payable".into(), String::new()),
            ],
        );
        entries.insert((bill.day, 3, format!("bill{}", bill.number)), text);
        if let Some(day) = bill.paid.filter(|d| *d < end) {
            let mut text = format!(
                "{} {v} | Paid bill {b}  ; bill: {b}, vendor: {v}{flag}\n",
                day.iso(),
                v = bill.vendor,
                b = bill.number
            );
            postings(
                &mut text,
                &[
                    ("liabilities:accounts payable".into(), usd(bill.cents)),
                    ("assets:bank:checking".into(), String::new()),
                ],
            );
            entries.insert((day, 4, format!("paid{}", bill.number)), text);
        }
    }
    for day in start.through(end) {
        // A design tool subscription on the 3rd.
        if day.day_of_month() == 3 {
            let mut text = format!("{} Sketchbook Cloud | monthly plan\n", day.iso());
            postings(
                &mut text,
                &[
                    ("expenses:studio:software".into(), usd(1_600)),
                    ("assets:bank:checking".into(), String::new()),
                ],
            );
            entries.insert((day, 5, "sub".into()), text);
        }
        // Last month's sales tax goes to the state on the 20th.
        if day.day_of_month() == 20 {
            let last_month = day.minus(25).month();
            if let Some(&tax) = tax_by_month.get(&last_month).filter(|t| **t > 0) {
                let mut text = format!(
                    "{} Department of Revenue | Sales tax for {last_month}\n",
                    day.iso()
                );
                postings(
                    &mut text,
                    &[
                        ("liabilities:sales-tax".into(), usd(tax)),
                        ("assets:bank:checking".into(), String::new()),
                    ],
                );
                entries.insert((day, 6, "tax".into()), text);
            }
        }
    }
    for text in entries.values() {
        out.push('\n');
        out.push_str(text);
    }
    out
}

pub(crate) fn time_journal(today: &str) -> String {
    let start = Day::of(today).minus(TIME_DAYS - 1);
    let mut out = header("Juniper Studio's hours, by client.", today);
    for (customer, slug) in CUSTOMERS {
        let _ = writeln!(
            out,
            "account time:clients:{slug:<18} ; billable: yes, customer: {customer}"
        );
    }
    let _ = write!(
        out,
        "account time:studio:admin                ; billable: no\n\
         account time:studio:shopfront            ; billable: no\n\
         \n\
         ; The goal: twenty billable hours a week.\n\
         ~ weekly from {}\n    (time:clients)  20\n\
         \n\
         include time.timedot\n",
        start.iso()
    );
    out
}

/// How far back the hours go.
const TIME_DAYS: i64 = 10 * 7;

pub(crate) fn time_timedot(today: &str) -> String {
    let end = Day::of(today);
    let start = end.minus(TIME_DAYS - 1);
    let invoices = invoices(today);
    let mut out = header(
        "Juniper Studio's hours (timedot: a number is hours, a dot a quarter hour).",
        today,
    );
    for day in start.through(end).filter(|d| d.is_weekday()) {
        let mut rng = Rng::day(SALT ^ 0x7143, day.0);
        let mut lines = String::new();
        let mut clients: Vec<usize> = (0..CUSTOMERS.len()).collect();
        // Two clients a day, in an order that changes.
        let first = rng.range(0, 3) as usize;
        clients.rotate_left(first);
        for &c in &clients[..2] {
            let quarters = rng.range(4, 16);
            let (_, slug) = CUSTOMERS[c];
            let billed = (end.0 - day.0 > 21)
                .then(|| {
                    invoices
                        .iter()
                        .find(|i| i.customer == c && i.day >= day)
                        .map(|i| i.number)
                })
                .flatten();
            let comment = billed
                .map(|n| format!("  ; invoice: {n}"))
                .unwrap_or_default();
            let _ = writeln!(
                lines,
                "time:clients:{slug:<18} {}{comment}",
                hours(quarters)
            );
        }
        let _ = writeln!(
            lines,
            "time:studio:admin                {}",
            ".".repeat(rng.range(1, 3) as usize)
        );
        if rng.chance(40) {
            let _ = writeln!(
                lines,
                "time:studio:shopfront            {}",
                hours(rng.range(2, 8))
            );
        }
        let _ = write!(out, "\n{}\n{lines}", day.iso());
    }
    out
}

/// Quarter hours as hours: `1.75`.
fn hours(quarters: i64) -> String {
    match quarters % 4 {
        0 => format!("{}", quarters / 4),
        q => format!("{}.{}", quarters / 4, [0, 25, 5, 75][q as usize]),
    }
}
