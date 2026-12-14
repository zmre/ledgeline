//! The generator of the **sample books**:
//! Ledgeline's sample household, the journal its "Try with sample data" and
//! iOS sample have always opened, with a small side business beside it that
//! bills through the invoicer. Both apps open what this writes: its output
//! as of [`REFERENCE_DATE`] is checked in as `ledgeline_core::sample_books`,
//! which each app writes, moved to the current month, whenever its sample
//! is opened. `just sample-books` rewrites the checked-in copy
//! ([`embeddable`], [`manifest`]); a test fails when the two differ.
//!
//! **How it is made.** Nothing here is a checked-in copy. The journal is
//! Ledgeline's sample ([`SAMPLE_JOURNAL`]) moved by whole months into the
//! month of `today` ([`date_shift::shift_into_month_of`]), plus the
//! business's account declarations, and its saved projection scenario
//! beside it. Everything after that goes through the code paths the app and
//! the CLI use: customers through `customer_edit` (a purchase order and a
//! template of its own on two of them), the snippet through `snippet_edit`,
//! the starter templates through [`starters`], each invoice as a draft
//! (`edit::create`), sent through `InvoiceBooks::send` (accrual books: the
//! receivable is booked, and a deferral row's recognition schedule
//! written), the deposit applied with `apply_deposit`, the void through the
//! CLI's own [`flows::void`], the `paid:` mirror by the reconciler, time
//! through the Time pages' setup and entries, and a contractor's bill
//! through To pay's `time::pay`. The customers' payments are what a bank
//! import plus Ledgeline's Match would leave: a deposit to checking out of
//! the receivable, `match:`-linked to the invoice (written with Ledgeline's
//! journal editor).
//!
//! **Determinism**: `today` is a parameter and nothing reads the
//! clock, so one `today` always writes the same bytes. The only randomness
//! in those code paths is a fresh id: the void's `match:` link and the
//! recognition schedule's id. Each is renamed to a fixed one, as the
//! payments' links are fixed.
//!
//! **What it holds**, with `T` = today (see [`INVOICES`] and [`TIME`]): one
//! invoice paid in full, a deposit invoice paid and then applied by its
//! final invoice, which is partly paid; one voided and reissued (the
//! reissue paid, on the Modern template its customer uses); one overdue,
//! whose care plan is deferred revenue with recognition entries due; one
//! sent and not yet due; one draft. A purchase order on Northwind's note,
//! with its attachment. Unbilled time for three customers, and a
//! contractor's time: some on a bill (an open payable), some waiting on To
//! pay. Every date is on or before `T`, every due date and the purchase
//! order's expiry within `T` + 30; the one later date is the recognition
//! schedule's `renewal-date:`, `T` + 37.

use std::path::Path;
use std::sync::Arc;

use chrono::{Days, NaiveDate};
use invoicer_core::books::{ApplyDeposit, BooksError, Send, Void};
use invoicer_core::customer_edit::{self, CustomerFields, PoFields};
use invoicer_core::customers::{ContactKind, Labelled};
use invoicer_core::draft::{DraftRow, NewInvoice};
use invoicer_core::edit;
use invoicer_core::frontmatter;
use invoicer_core::reconcile::{self, ReconcileOptions};
use invoicer_core::session::Session;
use invoicer_core::snippet_edit::{self, SnippetFields};
use ledgeline_core::accrual::{INVOICE_TAG, RECOGNITION_TAG, VOID_TAG};
use ledgeline_core::date_shift;
use ledgeline_core::edit::{InsertPosition, JournalEditor};
use ledgeline_core::matching::MATCH_TAG;
use ledgeline_core::model::Transaction;
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use serde_json::{Value, json};

use crate::{flows, starters};

/// Ledgeline's sample household journal, the base the sample books are
/// built on (`fixtures/sample.journal`).
pub use ledgeline_core::SAMPLE_JOURNAL;
use ledgeline_core::sample_books;
pub use ledgeline_core::sample_books::{MAIN_FILE, MARKER, REFERENCE_DATE, SampleError};
use ledgeline_core::{SAMPLE_PROJECTION, SAMPLE_PROJECTION_FILE};

/// Where sending a deferral writes its recognition schedule (Ledgeline's
/// default `recognition-file`), beside the journal and never included by it.
const RECOGNITION_FILE: &str = "recognition.journal";

/// The business's books, after Ledgeline's sample: the accounts the
/// invoicer books to. `kpi: receivable` is what turns the accrual gate on.
const BUSINESS_ACCOUNTS: &str = "
; ---------- Juniper Studio (the Invoicer's sample) ----------
; The household's evening and weekend side business, invoiced with
; Ledgeline Invoicer. Its invoices are the notes under invoices/; sending one
; books it here, and each payment is matched to its invoice.

account assets:accounts receivable      ; type: A, kpi: receivable
account liabilities:accounts payable    ; type: L, kpi: payable
account liabilities:customer-deposits   ; type: L
account liabilities:deferred-revenue    ; type: L
account income:consulting               ; type: R
account expenses:contractors            ; type: X
";

const SETTINGS: &str = "\
# The Invoicer's sample books: Ledgeline's sample household, plus Juniper
# Studio, its side business. Rewritten every time the sample is opened.

[invoicer]
company = \"[[Juniper Studio]]\"
receivable-account = \"assets:accounts receivable\"
revenue-account = \"income:consulting\"
deposit-account = \"liabilities:customer-deposits\"
number-start = 1001
";

const RECEIVABLE: &str = "assets:accounts receivable";
const CHECKING: &str = "assets:bank:checking";

const COMPANY_FILE: &str = "company/Juniper Studio.md";
const COMPANY: &str = "\
---
title: Juniper Studio
type: organization
emails:
  - billing: hello@juniperstudio.example
phones:
  - work: \"+1 (541) 555-0127\"
addresses:
  - work: |
      88 Alder Street
      Eugene, OR 97401
---

The sample household's side business: websites, care plans and product
photos for small businesses, in the evenings and at weekends. Invoices are
from this note (`[invoicer] company`).
";

const CATALOG: &str = "\
---
title: Catalog
type: catalog
---

| Code  | Description                  | Unit | Rate   | *Account*         |
|:------|:-----------------------------|:-----|-------:|:------------------|
| WEB   | Small business website       | ea   | $2,400 | income:consulting |
| DEV   | Design and development       | h    | $95    | income:consulting |
| CARE  | Website care plan            | mo   | $150   | income:consulting |
| PHOTO | Product photography session  | ea   | $350   | income:consulting |
";

/// The snippet the customers' invoices end with.
const PAYMENT_SNIPPET: &str = "Bank transfer";

/// Northwind's purchase order, quoted on its invoices.
const PO_REFERENCE: &str = "PO 4471";

/// The purchase order's attachment: a note with its details, as a scanned
/// PDF would be in real books.
const PO_FILE: &str = "customers/pos/Northwind PO 4471.md";
const PO_NOTE: &str = "\
---
title: Northwind PO 4471
---

Purchase order 4471 from Northwind Traders, for the online shop: design,
build and launch, not to exceed $12,000. Quote the PO number on every
invoice.
";

/// One customer of the sample.
struct SampleCustomer {
    title: &'static str,
    kind: ContactKind,
    email: &'static str,
    address: &'static str,
    terms: u32,
    /// Its invoices end with the payment snippet.
    snippet: bool,
    /// Its own template (`invoice_template`), a starter's file name.
    template: Option<&'static str>,
    /// An open purchase order: reference, amount, and expiry (`T + days`).
    po: Option<(&'static str, &'static str, i64)>,
    body: &'static str,
}

const CUSTOMERS: [SampleCustomer; 4] = [
    SampleCustomer {
        title: "Bluebird Bakery",
        kind: ContactKind::Organization,
        email: "orders@bluebirdbakery.example",
        address: "14 Mill Street\nEugene, OR 97402",
        terms: 15,
        snippet: true,
        template: None,
        po: None,
        body: "The bakery on Mill Street: the website, its photos, and the care plan since.",
    },
    SampleCustomer {
        title: "Northwind Traders",
        kind: ContactKind::Organization,
        email: "ap@northwind.example",
        address: "2200 Harbor Way, Suite 300\nPortland, OR 97209",
        terms: 30,
        snippet: true,
        template: None,
        po: Some((PO_REFERENCE, "$12,000", 30)),
        body: "The online shop project: a deposit up front, the rest on delivery. Quote the PO.",
    },
    SampleCustomer {
        title: "Harbor Dental",
        kind: ContactKind::Organization,
        email: "office@harbordental.example",
        address: "510 Coast Highway\nFlorence, OR 97439",
        terms: 30,
        snippet: true,
        template: None,
        po: None,
        body: "On the monthly care plan. Slow to pay: a friendly reminder usually does it.",
    },
    SampleCustomer {
        title: "Maya Patel",
        kind: ContactKind::Person,
        email: "maya@patel.example",
        address: "77 Willow Lane\nSpringfield, OR 97477",
        terms: 14,
        snippet: false,
        template: Some("modern.html"),
        po: None,
        body: "A photographer's portfolio site, so her invoices use the Modern template. Pays by \
               bank transfer within the week.",
    },
];

/// A bill-table row: a catalog item (`CODE:QTY`) or a typed row
/// (`DESC|QTY|RATE|ACCOUNT`, `edit::row_spec`).
#[derive(Clone, Copy)]
enum Row {
    Item(&'static str),
    Typed(&'static str),
}

/// What happens to an invoice after it is drafted.
#[derive(Clone, Copy)]
enum Fate {
    /// Left a draft.
    Draft,
    /// Sent, nothing paid.
    Sent,
    /// Sent, then paid `cents` on day `T + at`.
    Paid { at: i64, cents: i64 },
    /// Sent, then voided on day `T + at`.
    Voided { at: i64 },
}

/// One invoice of the sample's story.
struct SampleInvoice {
    number: &'static str,
    customer: &'static str,
    /// Issue date, `T + day` (never after today).
    day: i64,
    reference: Option<&'static str>,
    prose: Option<&'static str>,
    rows: &'static [Row],
    /// The deposit invoice this final invoice applies (all of it).
    applies_deposit: Option<&'static str>,
    /// `deposit_for` (a deposit invoice).
    deposit_for: Option<&'static str>,
    via: &'static str,
    fate: Fate,
}

/// The story, in the order it happens (every write is dated: drafting,
/// sending, payments and the void come in date order, so the books read in
/// date order too).
const INVOICES: [SampleInvoice; 8] = [
    SampleInvoice {
        number: "1001",
        customer: "Bluebird Bakery",
        day: -110,
        reference: None,
        prose: Some("The new website is live. Thank you for the photos day, too!"),
        rows: &[Row::Item("WEB:1"), Row::Item("PHOTO:1")],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Paid {
            at: -101,
            cents: 275_000,
        },
    },
    SampleInvoice {
        number: "1002",
        customer: "Northwind Traders",
        day: -80,
        reference: Some(PO_REFERENCE),
        prose: Some("Half of the online shop proposal, before the work starts."),
        rows: &[Row::Typed(
            "Deposit: 50% of the online shop proposal ($6,000)||$3,000.00|liabilities:customer-deposits",
        )],
        applies_deposit: None,
        deposit_for: Some("Online shop proposal"),
        via: "email",
        fate: Fate::Paid {
            at: -73,
            cents: 300_000,
        },
    },
    SampleInvoice {
        number: "1003",
        customer: "Maya Patel",
        day: -64,
        reference: None,
        prose: None,
        rows: &[Row::Item("DEV:12")],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Voided { at: -62 },
    },
    SampleInvoice {
        number: "1004",
        customer: "Maya Patel",
        day: -62,
        reference: None,
        prose: Some("This replaces invoice 1003, which counted two hours twice. Sorry!"),
        rows: &[Row::Item("DEV:10")],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Paid {
            at: -50,
            cents: 95_000,
        },
    },
    SampleInvoice {
        number: "1005",
        customer: "Harbor Dental",
        day: -55,
        reference: None,
        prose: Some("Three months of the care plan, and the new booking page."),
        // The care plan is earned a month at a time: a deferral, so the
        // books carry a recognition schedule (Home's Recognition due).
        rows: &[
            Row::Typed(
                "Website care plan (3 months)|3|$150|liabilities:deferred-revenue \u{2192} income:consulting, 3 months",
            ),
            Row::Item("DEV:4"),
        ],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Sent,
    },
    SampleInvoice {
        number: "1006",
        customer: "Northwind Traders",
        day: -21,
        reference: Some(PO_REFERENCE),
        prose: Some("The online shop is delivered. This is the balance, less your deposit."),
        rows: &[
            Row::Typed("Online shop: design and build||$6,000.00|income:consulting"),
            Row::Item("DEV:6"),
        ],
        applies_deposit: Some("1002"),
        deposit_for: None,
        via: "portal",
        fate: Fate::Paid {
            at: -6,
            cents: 200_000,
        },
    },
    SampleInvoice {
        number: "1007",
        customer: "Bluebird Bakery",
        day: -12,
        reference: None,
        prose: None,
        rows: &[Row::Item("CARE:1"), Row::Item("DEV:2")],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Sent,
    },
    SampleInvoice {
        number: "1008",
        customer: "Harbor Dental",
        day: 0,
        reference: None,
        prose: None,
        rows: &[Row::Item("CARE:1")],
        applies_deposit: None,
        deposit_for: None,
        via: "email",
        fate: Fate::Draft,
    },
];

/// A failed step, named: `step` says what was being done.
fn failed(step: &str) -> impl Fn(&dyn std::fmt::Display) -> SampleError + '_ {
    move |error| SampleError::Failed(format!("{step}: {error}"))
}

/// The dates of the story: `T + offset` as `YYYY-MM-DD`.
#[derive(Clone, Copy)]
struct Clock(NaiveDate);

impl Clock {
    fn parse(today: &str) -> Result<Self, SampleError> {
        let bad = || SampleError::BadDate(today.to_string());
        if today.len() != 10 {
            return Err(bad());
        }
        NaiveDate::parse_from_str(today, "%Y-%m-%d")
            .map(Self)
            .map_err(|_| bad())
    }

    fn day(self, offset: i64) -> String {
        let days = Days::new(offset.unsigned_abs());
        let date = if offset < 0 {
            self.0.checked_sub_days(days)
        } else {
            self.0.checked_add_days(days)
        };
        date.unwrap_or(self.0).format("%Y-%m-%d").to_string()
    }

    fn today(self) -> String {
        self.day(0)
    }
}

/// Generate the sample books into `folder` (created when missing) as of
/// `today` (`YYYY-MM-DD`), replacing an earlier sample there. Returns the
/// main journal, relative to `folder` ([`MAIN_FILE`]). The apps write the
/// checked-in copy instead (`ledgeline_core::sample_books::write`); this is
/// what `just sample-books` and its drift test run.
///
/// # Errors
/// [`SampleError::BadDate`]; [`SampleError::NotASample`] for a folder with
/// books in it that aren't the sample's (nothing is touched);
/// [`SampleError::Failed`] when a step fails (the folder may then hold a
/// partial sample, which the next call replaces).
pub fn generate_sample_books(folder: &Path, today: &str) -> Result<&'static str, SampleError> {
    let clock = Clock::parse(today)?;
    sample_books::prepare(folder)?;
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(folder));
    let write = |path: &str, text: &str| {
        let path = VaultPath::new(path).map_err(|e| failed(path)(&e))?;
        if let Some(parent) = path.parent().filter(|p| !p.is_root()) {
            vault
                .create_dir_all(&parent)
                .map_err(|e| failed(path.as_str())(&e))?;
        }
        vault
            .create_new(&path, text.as_bytes())
            .map(drop)
            .map_err(|e| failed(path.as_str())(&e))
    };
    write(MARKER, sample_books::MARKER_TEXT)?;
    let journal = format!(
        "{}{BUSINESS_ACCOUNTS}",
        date_shift::shift_into_month_of(SAMPLE_JOURNAL, &clock.today())
    );
    write(MAIN_FILE, &journal)?;
    write(
        SAMPLE_PROJECTION_FILE,
        &date_shift::shift_alongside(SAMPLE_JOURNAL, SAMPLE_PROJECTION, &clock.today()),
    )?;
    write("ledgeline.toml", SETTINGS)?;
    write(COMPANY_FILE, COMPANY)?;
    write(PO_FILE, PO_NOTE)?;

    let main = VaultPath::new(MAIN_FILE).map_err(|e| failed("the journal")(&e))?;
    let mut session =
        Session::open(Arc::clone(&vault), main).map_err(|e| failed("opening the books")(&e))?;
    let catalog_path = session
        .settings()
        .catalog
        .trim_start_matches('/')
        .to_string();
    write(&catalog_path, CATALOG)?;
    let starter = starters::DEFAULT;
    starters::copy_in(&mut session, starter).map_err(|e| failed("the starter template")(&e))?;
    {
        let (index, vault) = session.parts_mut();
        let catalog = VaultPath::new(&catalog_path).map_err(|e| failed("the catalog")(&e))?;
        index.refresh(vault, &[catalog]);
        snippet_edit::create(
            index,
            vault,
            &SnippetFields {
                title: Some(PAYMENT_SNIPPET.to_string()),
                kind: Some("payment".to_string()),
                body: Some(
                    "## Payment\n\nPlease pay by bank transfer to Juniper Studio, account \
                     000123456, routing 000987654, quoting the invoice number. Thank you!\n"
                        .to_string(),
                ),
            },
        )
        .map_err(|e| failed("the payment snippet")(&e))?;
    }
    for customer in &CUSTOMERS {
        add_customer(&mut session, clock, customer)?;
    }
    for invoice in &INVOICES {
        tell(&mut session, clock, invoice)?;
    }
    mirror(&mut session)?;
    track_time(&mut session, clock)?;
    Ok(MAIN_FILE)
}

/// Create a customer as the app's Add customer does, then give it the
/// payment snippet as its default (`snippets:`, which the form doesn't
/// edit).
fn add_customer(
    session: &mut Session,
    clock: Clock,
    customer: &SampleCustomer,
) -> Result<(), SampleError> {
    let step = failed(customer.title);
    let labelled = |value: &str| {
        Some(vec![Labelled {
            label: Some("billing".to_string()),
            value: value.to_string(),
        }])
    };
    // Its own template is copied in as the editor's template picker does.
    let invoice_template = match customer.template {
        Some(file) => {
            let starter = starters::STARTERS
                .iter()
                .find(|s| s.file == file)
                .ok_or_else(|| SampleError::Failed(format!("no starter {file}")))?;
            starters::copy_in(session, starter).map_err(|e| step(&e))?;
            starters::template_value(&session.settings().templates_dir, starter)
        }
        None => None,
    };
    let open_pos = customer.po.map(|(reference, amount, expires)| {
        vec![PoFields {
            reference: reference.to_string(),
            amount: Some(amount.to_string()),
            expires: Some(clock.day(expires)),
            attachment: Some(Some(format!("/{PO_FILE}"))),
            was: None,
        }]
    });
    let (index, vault) = session.parts_mut();
    let saved = customer_edit::create(
        index,
        vault,
        &CustomerFields {
            title: Some(customer.title.to_string()),
            kind: Some(customer.kind),
            emails: labelled(customer.email),
            addresses: labelled(customer.address),
            terms: Some(Some(customer.terms)),
            invoice_template,
            open_pos,
            body: Some(customer.body.to_string()),
            ..CustomerFields::default()
        },
    )
    .map_err(|e| step(&e))?;
    if customer.snippet {
        let text = vault.read_to_string(&saved.path).map_err(|e| step(&e))?;
        let text = frontmatter::set(&text, "snippets", json!([format!("[[{PAYMENT_SNIPPET}]]")]))
            .map_err(|e| step(&e))?;
        vault
            .write_atomic(&saved.path, text.as_bytes())
            .map_err(|e| step(&e))?;
        index.refresh(vault, std::slice::from_ref(&saved.path));
    }
    Ok(())
}

/// One invoice's story: drafted, then (unless it stays a draft) sent, then
/// paid or voided.
fn tell(session: &mut Session, clock: Clock, invoice: &SampleInvoice) -> Result<(), SampleError> {
    let step = failed(invoice.number);
    let date = clock.day(invoice.day);
    let catalogs = edit::catalogs(session.index());
    let words = session.settings().words.clone();
    let rows = invoice
        .rows
        .iter()
        .map(|row| match row {
            Row::Item(spec) => edit::catalog_row(&catalogs, spec),
            Row::Typed(spec) => edit::row_spec(spec, &words),
        })
        .collect::<Result<Vec<DraftRow>, _>>()
        .map_err(|e| step(&e))?;
    let new = NewInvoice {
        number: Some(invoice.number.to_string()),
        reference: invoice.reference.map(str::to_string),
        prose_before: invoice.prose.map(str::to_string),
        rows,
        extra: invoice
            .deposit_for
            .map(|what| ("deposit_for".to_string(), Value::from(what)))
            .into_iter()
            .collect(),
        ..NewInvoice::new(&format!("[[{}]]", invoice.customer), &date)
    };
    let booked = session.booked_numbers().to_vec();
    let booked: Vec<&str> = booked.iter().map(String::as_str).collect();
    {
        let (index, vault) = session.parts_mut();
        edit::create(index, vault, &new, &booked, false).map_err(|e| step(&e))?;
    }
    if let Some(deposit) = invoice.applies_deposit {
        let books = session.invoice_books();
        let (index, _) = session.parts_mut();
        books
            .apply_deposit(
                index,
                &ApplyDeposit {
                    number: invoice.number.to_string(),
                    deposit: deposit.to_string(),
                    amount: None,
                },
            )
            .map_err(|e| step(&e))?;
    }
    if matches!(invoice.fate, Fate::Draft) {
        return Ok(());
    }
    let books = session.invoice_books();
    {
        let (index, _) = session.parts_mut();
        books
            .send(
                index,
                &Send {
                    number: invoice.number.to_string(),
                    today: date,
                    sent_via: Some(invoice.via.to_string()),
                    expected: None,
                },
            )
            .map_err(|e| step(&e))?;
    }
    flows::reload(session).map_err(|e| step(&e))?;
    fix_recognition_id(session, invoice.number)?;
    match invoice.fate {
        Fate::Draft | Fate::Sent => Ok(()),
        Fate::Paid { at, cents } => pay(session, invoice, &clock.day(at), cents),
        Fate::Voided { at } => void(session, invoice.number, &clock.day(at)),
    }
}

/// Time not billed yet, for To bill and the Time pages: whose
/// (`None`: the owner's), on which day (`T + day`, every one this month or
/// last), on what, how long. Riley's is a contractor's: the earlier two are
/// on a bill already ([`CONTRACTOR_BILL`]), the last waits on To pay.
const TIME: [(i64, Option<&str>, &str, &str, &str); 9] = [
    (
        -10,
        Some(CONTRACTOR),
        "clients:bluebird-bakery",
        "3h",
        "holiday menu photo shoot",
    ),
    (
        -9,
        None,
        "clients:bluebird-bakery",
        "1h30m",
        "holiday menu page",
    ),
    (
        -9,
        Some(CONTRACTOR),
        "clients:bluebird-bakery",
        "2h",
        "photo retouching",
    ),
    (-8, None, "internal:admin", "30m", "invoices and receipts"),
    (
        -5,
        None,
        "clients:maya-patel",
        "2h",
        "gallery for the new series",
    ),
    (-3, None, "clients:bluebird-bakery", "45m", "photo uploads"),
    (
        -2,
        None,
        "clients:harbor-dental",
        "1h",
        "booking page fixes",
    ),
    (-1, None, "clients:maya-patel", "1h15m", "contact form"),
    (
        -1,
        Some(CONTRACTOR),
        "clients:bluebird-bakery",
        "1h30m",
        "menu photo reshoot",
    ),
];

/// The contractor's `person:` name on the time, and the timekeeper note
/// paying them (made by the Pay dialog's Create note).
const CONTRACTOR: &str = "riley";
const CONTRACTOR_NOTE: &str = "Riley Chen";

/// The contractor's bill: the reference (their own invoice number), its
/// date (`T + day`), and the time it pays (`T + from` through `T + to`).
const CONTRACTOR_BILL: (&str, i64, i64, i64) = ("RC-0142", -4, -30, -5);

/// Set time tracking up as the Time page's Set up does (a time account per
/// customer, billed as the catalog's `DEV`), add [`TIME`]'s entries as its
/// Entries page does, then pay the contractor's earlier time as To pay's
/// Create bill does.
fn track_time(session: &mut Session, clock: Clock) -> Result<(), SampleError> {
    use invoicer_core::time::TimeBooks;
    use invoicer_core::time::entries::{self, NewEntry};
    use invoicer_core::time::pay::{self, NewTimekeeper, PayLines, PayRequest};
    use ledgeline_core::time::TagRole;
    use ledgeline_core::time::book;

    let step = failed("time tracking");
    let books =
        TimeBooks::open(session.shared_vault(), session.main().clone()).map_err(|e| step(&e))?;
    let customers: Vec<String> = session
        .index()
        .customers()
        .into_iter()
        .map(|c| c.ledger_customer)
        .collect();
    let names: Vec<&str> = customers.iter().map(String::as_str).collect();
    let item = books.config.tags.name(TagRole::Item).to_string();
    let customer_tag = books.config.tags.name(TagRole::Customer).to_string();
    let seed: Vec<_> = book::default_seed(&names, &books.config)
        .into_iter()
        .map(|mut account| {
            if account.tags.iter().any(|(n, _)| *n == customer_tag) {
                account.tags.push((item.clone(), "DEV".to_string()));
            }
            account
        })
        .collect();
    let plan = book::setup_plan(
        session.vault(),
        session.main(),
        &books.config,
        None,
        &clock.today(),
        &seed,
    )
    .map_err(|e| step(&e))?;
    book::create(session.vault(), &plan).map_err(|e| step(&e))?;
    for (day, person, account, duration, note) in TIME {
        let book = books.load().map_err(|e| step(&e))?;
        entries::add(
            &books,
            book.as_ref(),
            None,
            &NewEntry {
                date: clock.day(day),
                account: account.to_string(),
                duration: duration.to_string(),
                note: note.to_string(),
                person: person.map(str::to_string),
            },
        )
        .map_err(|e| step(&e))?;
    }
    let (reference, day, from, to) = CONTRACTOR_BILL;
    let book = books
        .load()
        .map_err(|e| step(&e))?
        .ok_or_else(|| SampleError::Failed("time tracking: no time book".to_string()))?;
    let invoice_books = session.invoice_books();
    let (index, vault) = session.parts_mut();
    pay::create(
        &books,
        &book,
        index,
        vault,
        &invoice_books,
        &PayRequest {
            person: CONTRACTOR.to_string(),
            from: Some(clock.day(from)),
            to: Some(clock.day(to)),
            entries: None,
            lines: PayLines::Account,
            note: None,
            create_note: Some(NewTimekeeper {
                title: CONTRACTOR_NOTE.to_string(),
                kind: ContactKind::Person,
            }),
            rate: Some("$60".to_string()),
            expense_account: Some("expenses:contractors".to_string()),
            payable_account: None,
            terms: Some(15),
            save_to_note: true,
            date: Some(clock.day(day)),
            reference: Some(reference.to_string()),
            preview: false,
        },
        &clock.day(day),
    )
    .map_err(|e| failed("the contractor's bill")(&e))?;
    flows::reload(session).map_err(|e| step(&e))
}

/// The customer's payment, as a bank import and Ledgeline's Match leave it:
/// a deposit to checking out of the receivable, its receivable leg and the
/// invoice's both `match:`-linked (N:1, so a part payment leaves the link
/// open). The id is fixed (`pd<number>`), not drawn, so the sample is the
/// same bytes for the same `today`.
fn pay(
    session: &mut Session,
    invoice: &SampleInvoice,
    date: &str,
    cents: i64,
) -> Result<(), SampleError> {
    let step = failed(invoice.number);
    let id = format!("pd{}", invoice.number);
    let mut editor = JournalEditor::open_in(session.shared_vault(), session.main().clone())
        .map_err(|e| step(&e))?;
    let (txn, posting) = receivable_posting(editor.journal(), invoice.number)
        .ok_or_else(|| SampleError::Failed(format!("{}: not booked", invoice.number)))?;
    editor
        .set_posting_tag(txn, posting, MATCH_TAG, Some(&id))
        .map_err(|e| step(&e))?;
    let amount = money(cents);
    let customer = invoice.customer;
    let text = format!(
        "{date} {customer} | payment, invoice {number}\n    {CHECKING}  {amount}\n    \
         {RECEIVABLE}  -{amount}  ; customer: {customer}, {MATCH_TAG}:{id}\n",
        number = invoice.number,
    );
    let payment = one_transaction(&text).map_err(|e| step(&e))?;
    editor
        .add_transaction(&payment, InsertPosition::DateOrdered)
        .map_err(|e| step(&e))?;
    editor.save().map_err(|e| step(&e))?;
    flows::reload(session).map_err(|e| step(&e))
}

/// Void `number` as the CLI's `void` does, then give the reversal's link
/// the fixed id `vd<number>` (the void draws a fresh one).
fn void(session: &mut Session, number: &str, date: &str) -> Result<(), SampleError> {
    let step = failed(number);
    let request = Void {
        number: number.to_string(),
        date: date.to_string(),
        today: date.to_string(),
        expected: None,
    };
    let (written, _) = flows::void(session, &request);
    let voided = written.map_err(|e: BooksError| step(&e))?;
    let Some(drawn) = voided.done.link else {
        return Ok(());
    };
    let fixed = format!("vd{number}");
    let mut editor = JournalEditor::open_in(session.shared_vault(), session.main().clone())
        .map_err(|e| step(&e))?;
    let linked: Vec<_> = editor
        .journal()
        .transactions
        .iter()
        .flat_map(|txn| {
            txn.postings
                .iter()
                .enumerate()
                .filter(|(_, p)| p.tags.iter().any(|(n, v)| n == MATCH_TAG && *v == drawn))
                .map(|(at, _)| (txn.index, at))
        })
        .collect();
    for (txn, posting) in linked {
        editor
            .set_posting_tag(txn, posting, MATCH_TAG, Some(&fixed))
            .map_err(|e| step(&e))?;
    }
    editor.save().map_err(|e| step(&e))?;
    flows::reload(session).map_err(|e| step(&e))
}

/// Give the recognition schedule `number`'s booking started the fixed id
/// `rc<number>` (sending draws a fresh one), in the books and in the
/// recognition file, which name it as `recognition: <id>` and in the
/// schedule's heading (`· <id> ·`).
fn fix_recognition_id(session: &mut Session, number: &str) -> Result<(), SampleError> {
    let step = failed(number);
    let drawn: Vec<String> = session
        .journal()
        .transactions
        .iter()
        .filter(|txn| {
            txn.tags
                .iter()
                .any(|(n, v)| n == INVOICE_TAG && v.trim() == number)
        })
        .flat_map(|txn| &txn.postings)
        .flat_map(|p| &p.tags)
        .filter(|(n, _)| n == RECOGNITION_TAG)
        .map(|(_, v)| v.trim().to_string())
        .collect();
    let Some(drawn) = drawn.first() else {
        return Ok(());
    };
    let fixed = format!("rc{number}");
    let vault = session.shared_vault();
    for file in [MAIN_FILE, RECOGNITION_FILE] {
        let path = VaultPath::new(file).map_err(|e| step(&e))?;
        let text = vault.read_to_string(&path).map_err(|e| step(&e))?;
        let renamed = text
            .replace(
                &format!("{RECOGNITION_TAG}: {drawn}"),
                &format!("{RECOGNITION_TAG}: {fixed}"),
            )
            .replace(
                &format!("\u{b7} {drawn} \u{b7}"),
                &format!("\u{b7} {fixed} \u{b7}"),
            );
        vault
            .write_atomic(&path, renamed.as_bytes())
            .map_err(|e| step(&e))?;
    }
    flows::reload(session).map_err(|e| step(&e))
}

/// Mirror every sent invoice's payments into its `paid:`, as the app does
/// on open and after every write.
fn mirror(session: &mut Session) -> Result<(), SampleError> {
    let books = session.invoice_books();
    let loaded = books.load().map_err(|e| failed("the paid mirror")(&e))?;
    let matching = session.matching();
    let (index, _) = session.parts_mut();
    let report = reconcile::reconcile(
        &books,
        index,
        &loaded,
        &ReconcileOptions {
            only: None,
            dry_run: false,
            matching,
        },
    );
    match report.failed.first() {
        Some(failure) => Err(SampleError::Failed(format!(
            "the paid mirror: {}",
            failure.error
        ))),
        None => Ok(()),
    }
}

/// The invoice `number`'s receivable posting (its transaction and the
/// posting's place): the debit in the transaction tagged `invoice:` that
/// isn't a void.
fn receivable_posting(
    journal: &ledgeline_core::model::Journal,
    number: &str,
) -> Option<(ledgeline_core::model::Tindex, usize)> {
    let tagged = |tags: &[(String, String)], name: &str| tags.iter().any(|(n, _)| n == name);
    journal.transactions.iter().find_map(|txn| {
        let invoice = txn
            .tags
            .iter()
            .any(|(n, v)| n == INVOICE_TAG && v.trim() == number);
        (invoice && !tagged(&txn.tags, VOID_TAG)).then_some(())?;
        txn.postings
            .iter()
            .position(|p| p.account.0 == RECEIVABLE && !tagged(&p.tags, MATCH_TAG))
            .map(|at| (txn.index, at))
    })
}

/// The single transaction `text` holds.
fn one_transaction(text: &str) -> Result<Transaction, String> {
    ledgeline_core::parse::parse_journal(text, "payment")
        .map_err(|e| e.to_string())?
        .transactions
        .into_iter()
        .next()
        .ok_or_else(|| "no transaction".to_string())
}

/// `cents` as the sample's dollars: `$1,500.00`.
fn money(cents: i64) -> String {
    let whole = (cents / 100).to_string();
    let grouped = whole
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join(",");
    format!("${grouped}.{:02}", cents % 100)
}

/// What `just sample-books` checks in from a generated `folder`: every file
/// but the [`MARKER`] (each app writes its own) and the invoicer's undo
/// records, as `(path, text)` with `/` separators, sorted by path.
///
/// # Errors
/// When the folder can't be read, or a file isn't UTF-8 text (the apps
/// embed text only).
pub fn embeddable(folder: &Path) -> Result<Vec<(String, String)>, SampleError> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), String> {
        let mut entries = std::fs::read_dir(dir)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if relative == MARKER || relative.starts_with(".ledgeline-invoicer") {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out)?;
            } else {
                let text =
                    std::fs::read_to_string(&path).map_err(|e| format!("{relative}: {e}"))?;
                out.push((relative, text));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(folder, folder, &mut out).map_err(SampleError::Failed)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// The Rust that lists the checked-in files for `ledgeline_core`
/// (`src/sample_books_manifest.rs`): one `include_str!` per path, under
/// `sample_books/`.
#[must_use]
pub fn manifest(paths: &[&str]) -> String {
    let rows: String = paths
        .iter()
        .map(|path| format!("    ({path:?}, include_str!(\"sample_books/{path}\")),\n"))
        .collect();
    format!(
        "// @generated by `just sample-books` (ledgeline_invoicer::sample): the files\n\
         // under sample_books/, as of `REFERENCE_DATE`. Do not edit.\n\n\
         #[rustfmt::skip]\n\
         pub(super) const FILES: &[(&str, &str)] = &[\n{rows}];\n"
    )
}

#[cfg(test)]
#[path = "sample_tests.rs"]
mod tests;
