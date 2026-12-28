//! What the read commands show (ARCHITECTURE §6.4): `list`, `show`,
//! `check`, `customers list|show` and `config`, as serializable shapes the
//! CLI prints with `--json` and the HTTP API will return. The shapes are a
//! contract for scripts: fields are added, never renamed or removed.
//!
//! "Open" and "overdue" read the books when they can say
//! ([`BookStates::is_open`]: settlement links in accrual books, applied
//! payments in cash books, a zero total paid on its date), so a list is
//! right even before `reconcile` refreshes the `paid:` mirrors; an invoice
//! the books can't speak for (accrual, never booked) falls back to its
//! mirror. Overdue is open and due ([`crate::doc::Header::due_on`]) before
//! `today`.

use crate::attachment::{AttachmentView, home_dir};
use crate::company;
use crate::customers::{self, BillingContact, ContactKind, Customer, CustomerLookup};
use crate::doc::{Header, Invoice, Paid, Status};
use crate::frontmatter::Fields;
use crate::index::{DocumentIndex, IndexedDoc, ListFilter};
use crate::numbering::natural_cmp;
use crate::problem::{Problem, ProblemCode, Severity};
use crate::reconcile::{self, BookStates};
use crate::session::Session;
use crate::settings::Settings;
use crate::table::books::BooksEntry;
use crate::table::columns::Role;
use crate::table::{BillTable, RowKind};
use crate::templates;
use ledgeline_core::accrual::schedule::{Proration, Term};
use ledgeline_core::vault::{Vault, VaultError, VaultPath};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::HashMap;

pub mod account;
pub mod dashboard;
pub mod query;

pub use query::{Aged, CustomerQuery, CustomerSort, InvoiceSort, ListStatus, SortDir};

/// Whether a document is open by its `paid:` mirror alone: sent, and
/// `paid:` isn't a date.
#[must_use]
pub fn is_open(header: &Header) -> bool {
    header.status == Some(Status::Sent) && !matches!(header.paid, Some(Paid::Full { .. }))
}

/// Whether `doc` is open: by the books when given (and they can say), else
/// by its mirror.
#[must_use]
pub fn open_in(states: Option<&BookStates>, doc: &IndexedDoc) -> bool {
    states.map_or_else(|| is_open(&doc.header), |s| s.is_open(doc))
}

/// Whether `doc` is open at the end of `today`: by the books when given
/// ([`BookStates::is_open_on`]: dated by then, not paid in full by the
/// payments dated by then), else by its mirror (and its date).
#[must_use]
pub fn open_on(states: Option<&BookStates>, doc: &IndexedDoc, today: &str) -> bool {
    states.map_or_else(
        || is_open(&doc.header) && doc.header.date.as_deref().is_none_or(|date| date <= today),
        |s| s.is_open_on(doc, today),
    )
}

/// Whether `doc` is sent and still unpaid at the end of `today`, whatever its
/// own date ([`BookStates::is_unpaid_on`]): what tells an open invoice from a
/// paid one. An invoice dated later is unpaid, though not owed yet
/// ([`open_on`]).
#[must_use]
pub fn unpaid_on(states: Option<&BookStates>, doc: &IndexedDoc, today: &str) -> bool {
    states.map_or_else(|| is_open(&doc.header), |s| s.is_unpaid_on(doc, today))
}

/// Whether `doc` is overdue on `today`: open (as [`open_on`]) and due
/// before it.
#[must_use]
pub fn overdue_in(states: Option<&BookStates>, doc: &IndexedDoc, today: &str) -> bool {
    open_on(states, doc, today) && doc.header.due_on().is_some_and(|due| *due < *today)
}

/// The days money was received for `doc`: by the books when given (and
/// they can say: [`BookStates::money_received`]), else by its `paid:`
/// mirror (a partial payment's days, or the day it was paid in full).
#[must_use]
pub fn paid_dates(states: Option<&BookStates>, doc: &IndexedDoc) -> Vec<String> {
    if let Some(received) = states.and_then(|s| s.money_received(doc)) {
        return received.into_iter().map(|(date, _)| date).collect();
    }
    match &doc.header.paid {
        Some(Paid::Full { date }) => vec![date.clone()],
        Some(Paid::Partial { parts }) => parts.iter().map(|p| p.date.clone()).collect(),
        Some(Paid::No) | None => Vec::new(),
    }
}

/// Whether a document is overdue on `today`: open, and due before it.
#[must_use]
pub fn is_overdue(header: &Header, today: &str) -> bool {
    is_open(header) && header.due_on().is_some_and(|due| *due < *today)
}

/// Error and warning counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Errors.
    pub errors: usize,
    /// Warnings.
    pub warnings: usize,
}

impl Counts {
    /// The counts of `problems`.
    pub fn of<'a>(problems: impl IntoIterator<Item = &'a Problem>) -> Self {
        problems
            .into_iter()
            .fold(Self::default(), |c, p| match p.severity {
                Severity::Error => Self {
                    errors: c.errors + 1,
                    ..c
                },
                Severity::Warning => Self {
                    warnings: c.warnings + 1,
                    ..c
                },
            })
    }
}

/// One row of `list`.
#[derive(Debug, Clone, Serialize)]
pub struct DocEntry<'a> {
    /// The file, vault-relative.
    pub path: &'a VaultPath,
    /// Its title.
    pub title: &'a str,
    /// The frontmatter fields the invoicer reads.
    #[serde(flatten)]
    pub header: &'a Header,
    /// The amount due, as the table writes it; `None` when the table doesn't
    /// read.
    pub total: Option<&'a str>,
    /// The commodity.
    pub commodity: Option<&'a str>,
    /// Sent and not paid in full (by the books; else the `paid:` mirror).
    pub open: bool,
    /// Open and past due ([`crate::doc::Header::due_on`]).
    pub overdue: bool,
    /// What `check` finds in this file.
    pub problems: Counts,
}

/// `list`'s filters beyond [`ListFilter`], and its sort.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListQuery {
    /// Type, status and customer.
    pub filter: ListFilter,
    /// Only open documents.
    pub open: bool,
    /// Only overdue documents.
    pub overdue: bool,
    /// Only sent documents paid in full (sent and not open).
    pub paid: bool,
    /// Only documents dated on or after this day (YYYY-MM-DD).
    pub from: Option<String>,
    /// Only documents dated on or before this day.
    pub to: Option<String>,
    /// Only documents with money received on or after this day
    /// (the dashboard's "paid in the last N days").
    pub paid_from: Option<String>,
    /// Only documents with money received on or before this day.
    pub paid_to: Option<String>,
    /// Only open documents this many days past due.
    pub aged: Option<Aged>,
    /// Only documents whose number, title, customer, reference or total
    /// holds this text, any case.
    pub text: Option<String>,
    /// Only documents in this commodity (the dashboard's figures are per
    /// commodity).
    pub commodity: Option<String>,
    /// The column; `None` is the index's order, newest first.
    pub sort: Option<InvoiceSort>,
    /// Which way the column sorts.
    pub dir: SortDir,
}

impl ListQuery {
    /// The query with `status` applied: a `status:` value goes to the
    /// filter, paid, open and overdue to their flags.
    #[must_use]
    pub fn with_status(mut self, status: ListStatus) -> Self {
        match status {
            ListStatus::Draft => self.filter.status = Some(Status::Draft),
            ListStatus::Sent => self.filter.status = Some(Status::Sent),
            ListStatus::Void => self.filter.status = Some(Status::Void),
            ListStatus::Paid => {
                self.filter.status = Some(Status::Sent);
                self.paid = true;
            }
            ListStatus::Open => self.open = true,
            ListStatus::Overdue => self.overdue = true,
        }
        self
    }

    /// Whether `doc` passes the filters beyond [`ListFilter`]. Open,
    /// overdue and aged are as of the end of `today` ([`open_on`]), the rule
    /// the dashboard counts by.
    #[must_use]
    pub fn keeps(&self, doc: &IndexedDoc, states: Option<&BookStates>, today: &str) -> bool {
        let header = &doc.header;
        if let Some(commodity) = self.commodity.as_deref()
            && doc
                .summary
                .as_ref()
                .is_none_or(|s| s.commodity != commodity)
        {
            return false;
        }
        // Owed and paid are an invoice's: a credit note or an estimate is
        // never open, overdue or paid here (no `type:` is an invoice).
        if (self.open || self.overdue || self.paid || self.aged.is_some())
            && header.doc_type.unwrap_or(crate::doc::DocType::Invoice)
                != crate::doc::DocType::Invoice
        {
            return false;
        }
        let open = || open_on(states, doc, today);
        if (self.open || self.aged.is_some()) && !open() {
            return false;
        }
        if self.overdue && !overdue_in(states, doc, today) {
            return false;
        }
        if self.paid && (header.status != Some(Status::Sent) || unpaid_on(states, doc, today)) {
            return false;
        }
        let date = header.date.as_deref();
        if let Some(from) = &self.from
            && date.is_none_or(|d| d < from.as_str())
        {
            return false;
        }
        if let Some(to) = &self.to
            && date.is_none_or(|d| d > to.as_str())
        {
            return false;
        }
        if (self.paid_from.is_some() || self.paid_to.is_some())
            && !paid_dates(states, doc).iter().any(|d| {
                self.paid_from
                    .as_deref()
                    .is_none_or(|from| d.as_str() >= from)
                    && self.paid_to.as_deref().is_none_or(|to| d.as_str() <= to)
            })
        {
            return false;
        }
        if let Some(aged) = self.aged {
            let Some(due) = header.due_on() else {
                return false;
            };
            if !aged.holds(ledgeline_core::reports::periods::days_between(&due, today)) {
                return false;
            }
        }
        if let Some(text) = query::search_text(self.text.as_deref()) {
            let party = &header.invoicee;
            let link = party
                .link
                .as_deref()
                .map(|l| crate::notes::wikilink_target(l).unwrap_or(l));
            let total = doc.summary.as_ref().map(|s| s.total_text.as_str());
            let fields = [
                doc.number(),
                Some(doc.title.as_str()),
                party.name.as_deref(),
                link,
                header.reference.as_deref(),
                total,
            ];
            if !fields.into_iter().any(|f| query::contains_text(f, &text)) {
                return false;
            }
        }
        true
    }
}

/// The `customer` filter's name as the index matches it: a name no
/// customer's title answers to but one's `ledger_customer` (the books' name,
/// which the dashboard links with) does becomes that customer's title.
#[must_use]
pub fn customer_filter_name(index: &DocumentIndex, name: &str) -> String {
    let wanted = crate::notes::normalize_name(name);
    let customers = index.customers();
    if customers
        .iter()
        .any(|c| crate::notes::normalize_name(&c.contact.title) == wanted)
    {
        return name.to_string();
    }
    customers
        .iter()
        .find(|c| crate::notes::normalize_name(&c.ledger_customer) == wanted)
        .map_or_else(|| name.to_string(), |c| c.contact.title.clone())
}

/// Where a list row stands, for sorting by status: draft, open, overdue,
/// paid, void, anything else.
fn standing_rank(entry: &DocEntry<'_>) -> u8 {
    match entry.header.status {
        Some(Status::Draft) => 0,
        Some(Status::Sent) if entry.overdue => 2,
        Some(Status::Sent) if entry.open => 1,
        Some(Status::Sent) => 3,
        Some(Status::Void) => 4,
        _ => 5,
    }
}

/// `a` against `b` by `sort`, `dir` way round; equal when the column can't
/// tell them apart (the caller's order stands).
fn compare_rows(
    sort: InvoiceSort,
    dir: SortDir,
    a: (&IndexedDoc, &DocEntry<'_>),
    b: (&IndexedDoc, &DocEntry<'_>),
) -> std::cmp::Ordering {
    let customer = |d: &IndexedDoc| {
        let party = &d.header.invoicee;
        party
            .name
            .as_deref()
            .or_else(|| {
                party
                    .link
                    .as_deref()
                    .map(|l| crate::notes::wikilink_target(l).unwrap_or(l))
            })
            .map(crate::notes::normalize_name)
    };
    match sort {
        InvoiceSort::Number => {
            query::missing_last(a.0.number(), b.0.number(), dir, |x, y| natural_cmp(x, y))
        }
        InvoiceSort::Customer => query::missing_last(customer(a.0), customer(b.0), dir, Ord::cmp),
        InvoiceSort::Date => query::missing_last(
            a.0.header.date.as_deref(),
            b.0.header.date.as_deref(),
            dir,
            Ord::cmp,
        ),
        InvoiceSort::Due => query::missing_last(
            a.0.header.due().as_deref(),
            b.0.header.due().as_deref(),
            dir,
            Ord::cmp,
        ),
        InvoiceSort::Total => query::missing_last(
            a.0.summary
                .as_ref()
                .map(|s| (s.total, s.commodity.as_str())),
            b.0.summary
                .as_ref()
                .map(|s| (s.total, s.commodity.as_str())),
            dir,
            |x, y| x.0.cmp(&y.0).then_with(|| x.1.cmp(y.1)),
        ),
        InvoiceSort::Status => dir.apply(standing_rank(a.1).cmp(&standing_rank(b.1))),
    }
}

fn problem_counts(problems: &[Problem]) -> HashMap<&VaultPath, Counts> {
    let mut by_file: HashMap<&VaultPath, Vec<&Problem>> = HashMap::new();
    for problem in problems {
        if let Some(file) = &problem.file {
            by_file.entry(file).or_default().push(problem);
        }
    }
    by_file
        .into_iter()
        .map(|(file, found)| (file, Counts::of(found)))
        .collect()
}

fn entry<'a>(
    doc: &'a IndexedDoc,
    states: Option<&BookStates>,
    today: &str,
    counts: Counts,
) -> DocEntry<'a> {
    DocEntry {
        path: &doc.path,
        title: &doc.title,
        header: &doc.header,
        total: doc.summary.as_ref().map(|s| s.total_text.as_str()),
        commodity: doc.summary.as_ref().map(|s| s.commodity.as_str()),
        open: unpaid_on(states, doc, today),
        overdue: overdue_in(states, doc, today),
        problems: counts,
    }
}

/// `list`: matching documents, newest first unless `query` sorts them, each
/// with its `check` counts (`problems`, from [`problems`]). Open, overdue,
/// paid and aged read `states` (the books) when given, else the `paid:`
/// mirrors; days past due count to `today`.
#[must_use]
pub fn list<'a>(
    index: &'a DocumentIndex,
    states: Option<&BookStates>,
    problems: &[Problem],
    query: &ListQuery,
    today: &str,
) -> Vec<DocEntry<'a>> {
    let counts = problem_counts(problems);
    let mut rows: Vec<(&IndexedDoc, DocEntry<'a>)> = index
        .list(&query.filter)
        .into_iter()
        .filter(|d| query.keeps(d, states, today))
        .map(|d| {
            (
                d,
                entry(
                    d,
                    states,
                    today,
                    counts.get(&d.path).copied().unwrap_or_default(),
                ),
            )
        })
        .collect();
    if let Some(sort) = query.sort {
        // Stable: rows the column can't tell apart stay newest first.
        rows.sort_by(|a, b| compare_rows(sort, query.dir, (a.0, &a.1), (b.0, &b.1)));
    }
    rows.into_iter().map(|(_, entry)| entry).collect()
}

/// A deferred row's recognition terms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeferralView {
    /// The account it is recognized into.
    pub target_account: String,
    /// Whole months, for `N months`.
    pub months: Option<u32>,
    /// The last day, for `through D`.
    pub through: Option<String>,
    /// The first day of service, when written.
    pub service_start: Option<String>,
    /// Calendar-month proration.
    pub calendar: bool,
}

/// One bill-table row, as written and as computed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowView {
    /// 1-based row number in the table.
    pub row: usize,
    /// 1-based line in the document.
    pub line: usize,
    /// `item`, `adjustment`, `fixed-adjustment`, `total` or `spacer`.
    pub kind: &'static str,
    /// The description cell.
    pub description: String,
    /// The code cell.
    pub code: Option<String>,
    /// The quantity cell.
    pub quantity: Option<String>,
    /// The unit cell.
    pub unit: Option<String>,
    /// The rate cell (money, or a percentage on an adjustment).
    pub rate: Option<String>,
    /// The amount the arithmetic gives, formatted (`None` for a spacer).
    pub amount: Option<String>,
    /// The amount cell as written.
    pub written: String,
    /// Whether the amount is computed rather than as written.
    pub computed: bool,
    /// For an adjustment: the 1-based row it applies to.
    pub applies_to: Option<usize>,
    /// The books cell, canonical (`a → b, 12 months`).
    pub books: Option<String>,
    /// The account the row posts to.
    pub account: Option<String>,
    /// A deferred row's terms.
    pub deferral: Option<DeferralView>,
}

/// A written amount the arithmetic disagrees with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscrepancyView {
    /// 1-based row.
    pub row: usize,
    /// 1-based line.
    pub line: usize,
    /// As written (empty when blank).
    pub written: String,
    /// What the arithmetic gives.
    pub expected: String,
}

/// The bill table, computed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableView {
    /// The commodity.
    pub commodity: String,
    /// The amount due: the last total.
    pub total: String,
    /// Every body row.
    pub rows: Vec<RowView>,
    /// Written amounts that disagree (`recalc` fixes them).
    pub discrepancies: Vec<DiscrepancyView>,
}

fn kind_name(kind: RowKind) -> &'static str {
    match kind {
        RowKind::Spacer => "spacer",
        RowKind::Total => "total",
        RowKind::Adjustment(_) => "adjustment",
        RowKind::FixedAdjustment => "fixed-adjustment",
        RowKind::Item => "item",
    }
}

fn deferral_view(books: &BooksEntry) -> Option<DeferralView> {
    books.deferral().map(|d| DeferralView {
        target_account: d.target_account.clone(),
        months: match &d.term {
            Term::Months(n) => Some(*n),
            Term::Through(_) => None,
        },
        through: match &d.term {
            Term::Months(_) => None,
            Term::Through(end) => Some(end.clone()),
        },
        service_start: d.service_start.clone(),
        calendar: d.proration == Proration::Calendar,
    })
}

fn cell(table: &BillTable, row: usize, role: Role) -> Option<String> {
    let text = crate::table::money::plain(table.cell(row, role)).trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The bill table as [`TableView`].
///
/// # Errors
/// The table's [`crate::table::TableError`], as text.
pub fn table_view(
    table: &BillTable,
    words: &crate::table::words::Words,
    money: &crate::doc::Money,
) -> Result<TableView, crate::table::TableError> {
    let style = money.for_table(table);
    let evaluation = table.evaluate(words, &style)?;
    let discrepancies = table
        .check(words, &style)?
        .into_iter()
        .map(|d| DiscrepancyView {
            row: d.at.index + 1,
            line: d.at.line,
            written: d.written,
            expected: d.expected,
        })
        .collect();
    let rows = evaluation
        .rows
        .iter()
        .map(|r| {
            let i = r.at.index;
            RowView {
                row: i + 1,
                line: r.at.line,
                kind: kind_name(r.kind),
                description: crate::table::money::plain(&r.at.description)
                    .trim()
                    .to_string(),
                code: cell(table, i, Role::Item),
                quantity: cell(table, i, Role::Quantity),
                unit: cell(table, i, Role::Unit),
                rate: cell(table, i, Role::Rate),
                amount: r.amount.map(|a| style.format(a)),
                written: table.cell(i, Role::Amount).trim().to_string(),
                computed: r.computed,
                applies_to: r.applies_to.map(|t| t + 1),
                books: r.books.as_ref().map(ToString::to_string),
                account: r.books.as_ref().map(|b| b.account().as_str().to_string()),
                deferral: r.books.as_ref().and_then(deferral_view),
            }
        })
        .collect();
    Ok(TableView {
        commodity: style.commodity().to_string(),
        total: style.format(evaluation.total),
        rows,
        discrepancies,
    })
}

/// `show`: one document in full.
#[derive(Debug, Clone, Serialize)]
pub struct DocDetail<'a> {
    /// The file, vault-relative.
    pub path: &'a VaultPath,
    /// Its title.
    pub title: &'a str,
    /// The fields the invoicer reads (a draft's company details as they are
    /// now: [`crate::company`]).
    #[serde(flatten)]
    pub header: Cow<'a, Header>,
    /// Sent and not paid in full.
    pub open: bool,
    /// Open and past due.
    pub overdue: bool,
    /// Sent, and your company's details have changed since: Update from
    /// company would rewrite its copy ([`crate::company::differs`]).
    pub company_changed: bool,
    /// Every frontmatter field, lossless (custom fields included).
    pub frontmatter: Fields,
    /// The bill table, computed; `None` when there is none or it doesn't
    /// read (`problems` says why).
    pub table: Option<TableView>,
    /// Prose above the bill table, as written.
    pub prose_before: String,
    /// Prose below it (supporting tables included), as written.
    pub prose_after: String,
    /// What `check` finds in this file.
    pub problems: Vec<Problem>,
}

/// `show` for `doc`, reading its file once. A draft is shown as it follows
/// your company ([`company::as_shown`]).
///
/// # Errors
/// When the file can't be read.
pub fn show<'a>(
    session: &'a Session,
    doc: &'a IndexedDoc,
    problems: &[Problem],
    today: &str,
) -> Result<DocDetail<'a>, VaultError> {
    let settings = session.settings();
    let money = session.index().money();
    let source = session.vault().read_to_string(&doc.path)?;
    let shown = company::as_shown(session.index(), session.vault(), &source);
    let followed = matches!(shown, Cow::Owned(_));
    let invoice = Invoice::parse(shown.into_owned(), &settings.words);
    let header = if followed {
        Cow::Owned(invoice.header().clone())
    } else {
        Cow::Borrowed(&doc.header)
    };
    let table = invoice
        .bill_table()
        .ok()
        .flatten()
        .and_then(|t| table_view(t, &settings.words, money).ok());
    Ok(DocDetail {
        path: &doc.path,
        title: &doc.title,
        header,
        open: unpaid_on(Some(session.book_states()), doc, today),
        overdue: overdue_in(Some(session.book_states()), doc, today),
        company_changed: company::differs(session.index(), session.vault(), &invoice),
        frontmatter: invoice.frontmatter().fields.clone(),
        table,
        prose_before: invoice.prose_before().trim().to_string(),
        prose_after: invoice.prose_after().trim().to_string(),
        problems: problems
            .iter()
            .filter(|p| p.file.as_ref() == Some(&doc.path))
            .cloned()
            .collect(),
    })
}

/// `check`'s report.
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    /// Documents checked.
    pub documents: usize,
    /// Customers checked.
    pub customers: usize,
    /// Errors and warnings found.
    #[serde(flatten)]
    pub counts: Counts,
    /// Every problem, by file and line.
    pub problems: Vec<Problem>,
}

/// Every problem in the documents, customers and catalog, sorted by file and
/// line, without the books checks (`list` and `show` count these). Reads
/// the index's templates and catalogs, never their files.
#[must_use]
pub fn document_problems(session: &Session) -> Vec<Problem> {
    let index = session.index();
    let mut out = index.check(session.vault());
    out.extend(index.catalog_problems().cloned());
    out.extend(old_template_syntax(session));
    sort(&mut out);
    out
}

/// Templates in `templates-dir` still written in Tera 1 (MBR moved to
/// Tera 2), which no longer load: every invoice using one, or extending a
/// base that is one, shows an error page. Copies of the starters the user
/// never edited are upgraded when the books open, so what is left here was
/// edited (or is the user's own). Only that folder is read: it is where the
/// starters and their base are copied, and this runs on every list.
fn old_template_syntax(session: &Session) -> Vec<Problem> {
    let vault = session.vault();
    let Ok(dir) = VaultPath::new(session.settings().templates_dir.trim().trim_matches('/')) else {
        return Vec::new();
    };
    let Ok(entries) = vault.list_dir(&dir, Some(MAX_TEMPLATE_FILES)) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|e| e.is_file() && e.name().to_ascii_lowercase().ends_with(".html"))
        .filter_map(|e| {
            let (bytes, _) = vault
                .read_pinned(&e.path, Some(templates::MAX_TEMPLATE_BYTES))
                .ok()?;
            let (line, what) = templates::tera1_syntax(&String::from_utf8(bytes).ok()?)?;
            Some(
                Problem::error(
                    ProblemCode::OldTemplateSyntax,
                    format!(
                        "this template uses {what}, from Tera 1; MBR now reads templates as \
                         Tera 2, so it doesn't load"
                    ),
                )
                .in_file(&e.path)
                .at_line(Some(line))
                .with_fix(
                    "update it as docs/invoicer/templates.md says under \"Upgrading from 0.3 \
                     or earlier\" (as_str → str, linebreaksbr → newlines_to_br)",
                    None,
                ),
            )
        })
        .collect()
}

/// At most this many entries of `templates-dir` are read for
/// [`old_template_syntax`].
const MAX_TEMPLATE_FILES: usize = 500;

fn sort(out: &mut [Problem]) {
    out.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.message.cmp(&b.message))
    });
}

/// The books checks ([`reconcile::audit`]): duplicate numbers, missing and
/// orphan transactions, moved `document:` paths, booked drafts, voids on
/// one side, books out of date and stale mirrors.
/// `only` limits them to those invoice numbers.
#[must_use]
pub fn books_problems(session: &Session, only: Option<&[String]>) -> Vec<Problem> {
    match session.loaded() {
        Ok(loaded) => reconcile::audit(
            &session.invoice_books(),
            session.index(),
            &loaded,
            session.book_states(),
            only,
        ),
        Err(error) => vec![
            Problem::error(
                ProblemCode::Books,
                format!("the books can't be read for the books checks: {error}"),
            )
            .in_file(session.main()),
        ],
    }
}

/// Every problem in the documents, customers, catalog and books, sorted by
/// file and line.
#[must_use]
pub fn problems(session: &Session) -> Vec<Problem> {
    let mut out = document_problems(session);
    out.extend(books_problems(session, None));
    sort(&mut out);
    out
}

/// `check`.
#[must_use]
pub fn check(session: &Session) -> CheckReport {
    let problems = problems(session);
    CheckReport {
        documents: session.index().docs().count(),
        customers: session.index().customers().len(),
        counts: Counts::of(&problems),
        problems,
    }
}

/// One row of `customers list`.
#[derive(Debug, Clone, Serialize)]
pub struct CustomerEntry {
    /// The note.
    pub path: VaultPath,
    /// Its title.
    pub title: String,
    /// `person` or `organization`.
    pub kind: ContactKind,
    /// The `customer:` tag value in the books.
    pub ledger_customer: String,
    /// Net days.
    pub terms: Option<u32>,
    /// Who invoices go to.
    pub billing: BillingContact,
    /// The billing portal's name, when invoices go through one.
    pub portal: Option<String>,
    /// Documents billed to it.
    pub invoices: usize,
    /// Of those, the open ones.
    pub open: usize,
}

/// `customer`'s documents, newest first ([`DocumentIndex::billed_to`]).
pub(crate) fn billed_to<'a>(index: &'a DocumentIndex, customer: &Customer) -> Vec<&'a IndexedDoc> {
    index.billed_to(&customer.contact.path)
}

fn customer_entry(
    index: &DocumentIndex,
    states: Option<&BookStates>,
    customer: &Customer,
) -> CustomerEntry {
    let docs = billed_to(index, customer);
    CustomerEntry {
        path: customer.contact.path.clone(),
        title: customer.contact.title.clone(),
        kind: customer.contact.kind,
        ledger_customer: customer.ledger_customer.clone(),
        terms: customer.terms,
        billing: customer.billing_contact(index.site(), &index.settings().words),
        portal: customer.billing_portal.as_ref().map(|p| {
            p.name
                .clone()
                .or_else(|| p.url.clone())
                .unwrap_or_else(|| "portal".to_string())
        }),
        invoices: docs.len(),
        open: docs.iter().filter(|d| open_in(states, d)).count(),
    }
}

/// `customers list`, by title. Open counts read `states` (the books) when
/// given.
#[must_use]
pub fn customers(index: &DocumentIndex, states: Option<&BookStates>) -> Vec<CustomerEntry> {
    let mut all: Vec<CustomerEntry> = index
        .customers()
        .iter()
        .map(|c| customer_entry(index, states, c))
        .collect();
    all.sort_by(|a, b| {
        crate::notes::normalize_name(&a.title)
            .cmp(&crate::notes::normalize_name(&b.title))
            .then_with(|| a.path.cmp(&b.path))
    });
    all
}

/// `customers show`.
#[derive(Debug, Clone, Serialize)]
pub struct CustomerDetail<'a> {
    /// The list row.
    #[serde(flatten)]
    pub entry: CustomerEntry,
    /// The contact fields: emails, addresses, company.
    pub contact: &'a crate::customers::Contact,
    /// `revenue_account`.
    pub revenue_account: Option<&'a str>,
    /// `invoice_template`.
    pub invoice_template: Option<&'a str>,
    /// `contracts:`, resolved.
    pub contracts: Vec<AttachmentView>,
    /// `billing_portal:`.
    pub billing_portal: Option<&'a crate::customers::BillingPortal>,
    /// `open_pos:`.
    pub open_pos: &'a [crate::customers::OpenPo],
    /// Each open PO with what has been invoiced against it,
    /// in `open_pos` order.
    pub po_usage: Vec<PoUsage>,
    /// `snippets:` (default snippets, as written).
    pub snippets: &'a [String],
    /// Its documents, newest first.
    pub documents: Vec<DocEntry<'a>>,
    /// What `check` finds in the customer note.
    pub problems: Vec<Problem>,
}

/// An open PO and what its customer's sent invoices quoting it add up to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PoUsage {
    /// What the customer quotes back.
    pub reference: String,
    /// The PO's amount, as written.
    pub amount: Option<String>,
    /// When it expires.
    pub expires: Option<String>,
    /// Expired before `today`.
    pub expired: bool,
    /// The numbers of the sent invoices (not drafts, not void) whose
    /// `reference` is this PO's (any case), oldest first.
    pub invoices: Vec<String>,
    /// Their totals added up, in the PO's commodity (the invoices' when the
    /// PO has no amount); `None` when there are none, or they are in
    /// another commodity than the PO's.
    pub invoiced: Option<String>,
    /// The amount less `invoiced` (negative when over); `None` without an
    /// amount that reads as money.
    pub remaining: Option<String>,
    /// Its `attachment:`, resolved.
    pub attachment: Option<AttachmentView>,
}

/// What has been invoiced against each of `customer`'s open POs, by
/// `docs` (the customer's documents) on `today`.
pub(crate) fn po_usage(
    index: &DocumentIndex,
    vault: &dyn Vault,
    customer: &Customer,
    docs: &[&IndexedDoc],
    today: &str,
) -> Vec<PoUsage> {
    let money = index.money();
    let home = home_dir();
    customer
        .open_pos
        .iter()
        .map(|po| {
            let wanted = crate::notes::normalize_name(&po.reference);
            let mut quoting: Vec<&IndexedDoc> = docs
                .iter()
                .copied()
                .filter(|d| d.header.status == Some(Status::Sent))
                .filter(|d| {
                    d.header
                        .reference
                        .as_deref()
                        .is_some_and(|r| crate::notes::normalize_name(r) == wanted)
                })
                .collect();
            quoting.sort_by(|a, b| a.header.date.cmp(&b.header.date));
            let amount = po.amount.as_deref().and_then(|a| money.read(a));
            let commodity = amount.as_ref().map(|(c, _)| c.clone()).or_else(|| {
                quoting
                    .iter()
                    .find_map(|d| d.summary.as_ref().map(|s| s.commodity.clone()))
            });
            let mut invoiced: Option<ledgeline_core::Dec> = None;
            let mut mixed = false;
            for doc in &quoting {
                match &doc.summary {
                    Some(s) if Some(&s.commodity) == commodity.as_ref() => {
                        let sum = invoiced.unwrap_or_else(ledgeline_core::Dec::zero);
                        invoiced = Some(sum.add(s.total).unwrap_or(sum));
                    }
                    _ => mixed = true,
                }
            }
            let invoiced = invoiced.filter(|_| !mixed);
            let format =
                |value: ledgeline_core::Dec| money.style(commodity.as_deref()).format(value);
            let remaining = amount.as_ref().filter(|_| !mixed).map(|(_, total)| {
                let used = invoiced.unwrap_or_else(ledgeline_core::Dec::zero);
                format(total.sub(used).unwrap_or(*total))
            });
            PoUsage {
                reference: po.reference.clone(),
                amount: po.amount.clone(),
                expires: po.expires.clone(),
                expired: po.expires.as_deref().is_some_and(|e| e < today),
                invoices: quoting
                    .iter()
                    .filter_map(|d| d.number().map(str::to_string))
                    .collect(),
                invoiced: invoiced.map(format),
                remaining,
                attachment: po
                    .attachment
                    .as_ref()
                    .map(|a| a.view(&customer.contact.path, index.site(), vault, home.as_deref())),
            }
        })
        .collect()
}

/// The customer `name` names: a title, alias, file stem or `[[wikilink]]`.
///
/// # Errors
/// [`CustomerLookup`].
pub fn find_customer(index: &DocumentIndex, name: &str) -> Result<Customer, CustomerLookup> {
    customers::find_customer(
        index.site(),
        &VaultPath::root(),
        name,
        &index.settings().words,
    )
}

/// `customers show` for `customer`.
#[must_use]
pub fn customer_detail<'a>(
    session: &'a Session,
    customer: &'a Customer,
    problems: &[Problem],
    today: &str,
) -> CustomerDetail<'a> {
    let index = session.index();
    let counts = problem_counts(problems);
    let home = home_dir();
    let contracts = customer
        .contracts
        .iter()
        .map(|c| {
            c.view(
                &customer.contact.path,
                index.site(),
                session.vault(),
                home.as_deref(),
            )
        })
        .collect();
    let states = Some(session.book_states());
    let docs = billed_to(index, customer);
    CustomerDetail {
        entry: customer_entry(index, states, customer),
        contact: &customer.contact,
        revenue_account: customer.revenue_account.as_deref(),
        invoice_template: customer.invoice_template.as_deref(),
        contracts,
        billing_portal: customer.billing_portal.as_ref(),
        open_pos: &customer.open_pos,
        po_usage: po_usage(index, session.vault(), customer, &docs, today),
        snippets: &customer.snippets,
        documents: docs
            .into_iter()
            .map(|d| {
                entry(
                    d,
                    states,
                    today,
                    counts.get(&d.path).copied().unwrap_or_default(),
                )
            })
            .collect(),
        problems: problems
            .iter()
            .filter(|p| p.file.as_ref() == Some(&customer.contact.path))
            .cloned()
            .collect(),
    }
}

/// One posting of a transaction, as the books panel shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostingView {
    /// The account.
    pub account: String,
    /// Its amounts, each in the journal's style (`-$8,350.00`).
    pub amounts: Vec<String>,
}

/// One transaction the books hold under an invoice's number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntryView {
    /// Its date.
    pub date: String,
    /// Its description.
    pub description: String,
    /// The journal file it is in, relative to the books folder (or its file
    /// name, when it is outside the folder): never a full local path.
    pub file: String,
    /// Its first line in that file.
    pub line: u32,
    /// Its postings, in file order.
    pub postings: Vec<PostingView>,
}

/// One payment or credit against an invoice's receivable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceivedView {
    /// When.
    pub date: String,
    /// How much, in the journal's style.
    pub amount: String,
    /// `payment` (money came in) or `credit` (a credit note, a write-off).
    pub kind: &'static str,
    /// The settling transaction's description.
    pub description: String,
    /// Where it came from: the transaction's other accounts (the bank, a
    /// credit's account), not the receivable.
    pub from: Vec<String>,
    /// The journal file it is in (as [`EntryView::file`]).
    pub file: String,
    /// Its first line in that file.
    pub line: u32,
    /// How it was matched to the invoice: `link` (a `match:` link),
    /// `number` (the invoice number it names) or `fifo` (the customer's
    /// oldest open invoice), as the books' receivable matching reads them.
    pub matched_by: &'static str,
}

/// Where an invoice stands with the books, in one line: what the Books
/// panel says first ("Paid in full on …", "Partly paid: $X of $Y, $Z due").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettlementView {
    /// `paid`, `partial`, `unpaid` or `void`.
    pub state: &'static str,
    /// What it is for, in the journal's style.
    pub total: String,
    /// What has been paid or credited.
    pub paid: String,
    /// What is left to pay.
    pub outstanding: String,
    /// When it was paid in full.
    pub paid_on: Option<String>,
    /// When it is due ([`crate::doc::Header::due`]).
    pub due_date: Option<String>,
}

/// An invoice's receivable posting (accrual books).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceivableView {
    /// The receivable account.
    pub account: String,
    /// What was booked.
    pub amount: String,
    /// What is left to settle.
    pub outstanding: String,
    /// `open`, `partial`, `paid` or `void`.
    pub state: &'static str,
    /// Its payments and credits, oldest first.
    pub payments: Vec<ReceivedView>,
}

/// A cash-books payment applied to an invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PaymentView {
    /// The payment transaction.
    #[serde(flatten)]
    pub entry: EntryView,
    /// What it paid toward the invoice.
    pub amount: String,
}

/// What the books say about one invoice: the Books panel (ARCHITECTURE
/// §6.3), read-only. `GET /api/invoices/{num}/books`.
#[derive(Debug, Clone, Serialize)]
pub struct InvoiceBooksView {
    /// The books' basis.
    pub basis: crate::books::Basis,
    /// `invoice_num`, when the document has one.
    pub number: Option<String>,
    /// `status`.
    pub status: Option<Status>,
    /// The transactions it is booked as (one, normally).
    pub bookings: Vec<EntryView>,
    /// Its receivable (accrual books, once booked).
    pub receivable: Option<ReceivableView>,
    /// The reversals that void it.
    pub voids: Vec<EntryView>,
    /// Cash books: the payments applied to it.
    pub payments: Vec<PaymentView>,
    /// What the books say `paid:` should be, when they can say.
    pub books_paid: Option<reconcile::BooksPaid>,
    /// The `paid:` mirror the books say (`no`, a date, `partial …`).
    pub books_paid_text: Option<String>,
    /// The `paid:` mirror as the file writes it.
    pub paid: Option<Paid>,
    /// Whether the file's mirror says what the books say (`None` when the
    /// books can't say).
    pub in_step: Option<bool>,
    /// Where it stands, in one line (a sent or void invoice the books can
    /// say something about).
    pub settlement: Option<SettlementView>,
    /// When the file's `paid:` mirror disagrees with the books: that, in
    /// plain words.
    pub mirror_problem: Option<String>,
    /// What `check` finds in the books for this invoice.
    pub problems: Vec<Problem>,
}

fn payment_state(state: ledgeline_core::accrual::receivables::PaymentState) -> &'static str {
    use ledgeline_core::accrual::receivables::PaymentState;
    match state {
        PaymentState::Open => "open",
        PaymentState::Partial => "partial",
        PaymentState::Paid => "paid",
        PaymentState::Void => "void",
    }
}

/// A journal file as the panel names it: by the books folder, else by its
/// file name (never a full local path).
fn journal_file(session: &Session, file: &std::path::Path) -> String {
    session.vault().vault_path(file).map_or_else(
        |_| {
            file.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        },
        |p| p.to_string(),
    )
}

/// A payment or credit on `receivable`, as the panel shows it.
fn received_view(
    session: &Session,
    receivable: &reconcile::ReceivableState,
    settled: &reconcile::SettledBy,
    style: &crate::table::money::MoneyStyle,
) -> ReceivedView {
    let txn = session.journal().transactions.get(settled.position);
    let mut from: Vec<String> = Vec::new();
    for posting in txn.map(|t| t.postings.as_slice()).unwrap_or_default() {
        let account = &posting.account.0;
        if account != &receivable.account && !from.contains(account) {
            from.push(account.clone());
        }
    }
    ReceivedView {
        date: settled.date.clone(),
        amount: style.format(settled.amount),
        kind: if settled.credit { "credit" } else { "payment" },
        description: txn.map(|t| t.description.clone()).unwrap_or_default(),
        from,
        file: txn
            .map(|t| journal_file(session, &t.source_file))
            .unwrap_or_default(),
        line: txn.map_or(0, |t| t.source_span.0.line),
        matched_by: settled.source.as_str(),
    }
}

/// The transaction at `source`, as the panel shows it.
fn entry_view(session: &Session, source: &reconcile::Source) -> EntryView {
    let money = session.index().money();
    let txn = session.journal().transactions.get(source.position);
    let file = journal_file(session, &source.file);
    EntryView {
        date: source.date.clone(),
        description: txn.map(|t| t.description.clone()).unwrap_or_default(),
        file,
        line: source.line,
        postings: txn
            .map(|t| {
                t.postings
                    .iter()
                    .map(|p| PostingView {
                        account: p.account.0.clone(),
                        amounts: p
                            .amounts
                            .iter()
                            .map(|a| money.style(Some(&a.commodity.0)).format(a.quantity))
                            .collect(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// The Books panel for `doc`: what the journal holds under its number.
#[must_use]
pub fn invoice_books(session: &Session, doc: &IndexedDoc) -> InvoiceBooksView {
    let states = session.book_states();
    let money = session.index().money();
    let commodity = doc.summary.as_ref().map(|s| s.commodity.as_str());
    let style = money.style(commodity);
    let number = doc.number().map(str::to_string);
    let standing = number.as_deref().and_then(|n| states.standing(n));
    let entries = |sources: &mut dyn Iterator<Item = &reconcile::Source>| -> Vec<EntryView> {
        sources.map(|s| entry_view(session, s)).collect()
    };
    let bookings = standing.map_or_else(Vec::new, |s| {
        entries(&mut s.bookings.iter().map(|b| &b.source))
    });
    let voids = standing.map_or_else(Vec::new, |s| entries(&mut s.voids.iter()));
    let receivable = standing
        .and_then(|s| s.bookings.iter().find_map(|b| b.receivable.as_ref()))
        .map(|r| {
            let style = money.style(Some(&r.commodity));
            ReceivableView {
                account: r.account.clone(),
                amount: style.format(r.amount),
                outstanding: style.format(r.outstanding),
                state: payment_state(r.state),
                payments: r
                    .settled_by
                    .iter()
                    .map(|settled| received_view(session, r, settled, &style))
                    .collect(),
            }
        });
    let payments = standing.map_or_else(Vec::new, |s| {
        s.payments
            .iter()
            .map(|p| PaymentView {
                entry: entry_view(session, &p.source),
                amount: money.style(Some(&p.commodity)).format(p.amount),
            })
            .collect()
    });
    let books_paid = states.paid(doc);
    let in_step = books_paid
        .as_ref()
        .map(|b| b.agrees_with(doc.header.paid.as_ref(), &style));
    let problems = number.as_ref().map_or_else(Vec::new, |n| {
        books_problems(session, Some(std::slice::from_ref(n)))
    });
    let settlement = settlement(session, doc, standing, books_paid.as_ref());
    let mirror_problem = match (&books_paid, in_step) {
        (Some(books), Some(false)) => Some(mirror_problem(doc.header.paid.as_ref(), books, &style)),
        _ => None,
    };
    InvoiceBooksView {
        basis: session.basis(),
        number,
        status: doc.header.status,
        bookings,
        receivable,
        voids,
        payments,
        books_paid_text: books_paid.as_ref().map(|b| b.text(&style)),
        books_paid,
        paid: doc.header.paid.clone(),
        in_step,
        settlement,
        mirror_problem,
        problems,
    }
}

/// Where `doc` stands with the books, for the panel's first line: from its
/// receivable (accrual books), else from the payments applied to it (cash
/// books), else from what the books say its `paid:` should be. `None` for a
/// draft, or a sent invoice the books know nothing of (a problem says so).
fn settlement(
    session: &Session,
    doc: &IndexedDoc,
    standing: Option<&reconcile::Standing>,
    books_paid: Option<&reconcile::BooksPaid>,
) -> Option<SettlementView> {
    use ledgeline_core::accrual::receivables::PaymentState;
    let money = session.index().money();
    let due_date = doc.header.due().map(String::from);
    let paid_on = match books_paid {
        Some(reconcile::BooksPaid::Full { date }) => Some(date.clone()),
        _ => None,
    };
    if let Some(r) = standing.and_then(|s| s.bookings.iter().find_map(|b| b.receivable.as_ref())) {
        let style = money.style(Some(&r.commodity));
        let paid = if r.state == PaymentState::Void {
            ledgeline_core::Dec::zero()
        } else {
            r.amount.sub(r.outstanding).unwrap_or(r.amount)
        };
        let state = match r.state {
            PaymentState::Open => "unpaid",
            PaymentState::Partial => "partial",
            PaymentState::Paid => "paid",
            PaymentState::Void => "void",
        };
        return Some(SettlementView {
            state,
            total: style.format(r.amount),
            paid: style.format(paid),
            outstanding: style.format(r.outstanding),
            paid_on,
            due_date,
        });
    }
    if doc.header.status == Some(Status::Void) {
        let summary = doc.summary.as_ref();
        let style = money.style(summary.map(|s| s.commodity.as_str()));
        let total = summary.map_or_else(ledgeline_core::Dec::zero, |s| s.total);
        return Some(SettlementView {
            state: "void",
            total: style.format(total),
            paid: style.format(ledgeline_core::Dec::zero()),
            outstanding: style.format(ledgeline_core::Dec::zero()),
            paid_on: None,
            due_date,
        });
    }
    if doc.header.status != Some(Status::Sent) {
        return None;
    }
    let summary = doc.summary.as_ref()?;
    let style = money.style(Some(&summary.commodity));
    let applied = standing.map_or_else(ledgeline_core::Dec::zero, |s| {
        s.payments
            .iter()
            .filter(|p| p.commodity == summary.commodity)
            .fold(ledgeline_core::Dec::zero(), |sum, p| {
                sum.add(p.amount).unwrap_or(sum)
            })
    });
    let paid = if paid_on.is_some() {
        summary.total
    } else {
        applied
    };
    let outstanding = summary.total.sub(paid).unwrap_or(summary.total);
    let state = if paid_on.is_some() || (!summary.total.is_zero() && outstanding.mantissa <= 0) {
        "paid"
    } else if !paid.is_zero() {
        "partial"
    } else if session.basis() == crate::books::Basis::Accrual && books_paid.is_none() {
        // Accrual books, not booked: the missing transaction is a problem.
        return None;
    } else {
        "unpaid"
    };
    Some(SettlementView {
        state,
        total: summary.total_text.clone(),
        paid: style.format(paid),
        outstanding: style.format(if outstanding.mantissa < 0 {
            ledgeline_core::Dec::zero()
        } else {
            outstanding
        }),
        paid_on,
        due_date,
    })
}

/// The file's `paid:` mirror against the books', in plain words.
fn mirror_problem(
    written: Option<&Paid>,
    books: &reconcile::BooksPaid,
    style: &crate::table::money::MoneyStyle,
) -> String {
    let file_says = match written {
        None => "has no `paid:` line".to_string(),
        Some(Paid::No) => "says it is unpaid (`paid: no`)".to_string(),
        Some(Paid::Full { date }) => format!("says it was paid on {date}"),
        Some(Paid::Partial { parts }) => format!(
            "says it was partly paid ({})",
            parts
                .iter()
                .map(|p| format!("{} on {}", p.amount, p.date))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let books_say = match books {
        reconcile::BooksPaid::No => "nothing has been paid".to_string(),
        reconcile::BooksPaid::Full { date } => format!("it was paid in full on {date}"),
        reconcile::BooksPaid::Partial { parts } => format!(
            "it was partly paid ({})",
            parts
                .iter()
                .map(|p| format!("{} on {}", style.format_compact(p.amount), p.date))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!(
        "The invoice file {file_says}, but the books say {books_say}. The books are right: \
         the file's `paid:` line is rewritten from them when they change, or now with \
         `ledgeline-invoicer reconcile`."
    )
}

/// `[books]`, as `config` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct BooksView {
    /// `basis`, when set.
    pub basis: Option<&'static str>,
    /// `closed-through`, when set.
    pub closed_through: Option<String>,
    /// `recognition-file`, when set.
    pub recognition_file: Option<String>,
}

/// `config`: where the books are and the effective settings.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigView<'a> {
    /// The main journal, as a local path.
    pub journal: String,
    /// The books folder (the vault root).
    pub books_folder: String,
    /// `ledgeline.toml [books]` (shared with Ledgeline).
    pub books: BooksView,
    /// `ledgeline.toml [invoicer]`, defaults filled in, words included.
    pub invoicer: &'a Settings,
    /// What `[books]` ignored, and why.
    pub warnings: &'a [String],
}

/// `config`.
#[must_use]
pub fn config(session: &Session) -> ConfigView<'_> {
    let books = session.books_config();
    // The vault root is canonical, which on Windows is a `\\?\C:\…`
    // verbatim path; people (and Explorer) know it as `C:\…`. The identity
    // elsewhere.
    let shown = |path: &std::path::Path| dunce::simplified(path).display().to_string();
    ConfigView {
        journal: shown(&session.local_path(session.main())),
        books_folder: shown(session.vault().root()),
        books: BooksView {
            basis: books.basis.map(|b| b.code()),
            closed_through: books.closed_through.clone(),
            recognition_file: books.recognition_file.clone(),
        },
        invoicer: session.settings(),
        warnings: &books.warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn session(name: &str) -> Session {
        let journal = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name)
            .join("books.journal");
        Session::open_local(&journal).expect("opens")
    }

    /// An invoice with `terms` and no `due_date` is due `date +
    /// terms` for overdue, aging and the books alike; with neither, on its
    /// date.
    #[test]
    fn overdue_counts_from_terms_when_there_is_no_due_date() {
        let doc = |head: &str| {
            crate::doc::Invoice::parse(
                format!(
                    "---\ntype: invoice\nstatus: sent\ndate: 2026-11-01\n{head}paid: no\n---\n"
                )
                .as_str(),
                &crate::table::words::Words::default(),
            )
            .header()
            .clone()
        };
        let terms = doc("terms: 30\n");
        assert_eq!(terms.due().as_deref(), Some("2026-12-01"));
        assert!(!is_overdue(&terms, "2026-11-10"));
        assert!(!is_overdue(&terms, "2026-12-01"));
        assert!(is_overdue(&terms, "2026-12-02"));
        let written = doc("terms: 30\ndue_date: 2026-11-15\n");
        assert_eq!(written.due().as_deref(), Some("2026-11-15"));
        assert!(is_overdue(&written, "2026-11-16"));
        let neither = doc("");
        assert_eq!(neither.due(), None);
        assert_eq!(neither.due_on().as_deref(), Some("2026-11-01"));
        assert!(is_overdue(&neither, "2026-11-02"));
    }

    #[test]
    fn open_and_overdue_read_the_paid_mirror() {
        let session = session("accrual");
        let problems = problems(&session);
        let numbers = |query: ListQuery| -> Vec<String> {
            list(
                session.index(),
                Some(session.book_states()),
                &problems,
                &query,
                "2026-11-17",
            )
            .iter()
            .map(|d| {
                d.header
                    .number
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default()
            })
            .collect()
        };
        assert_eq!(
            numbers(ListQuery {
                open: true,
                ..ListQuery::default()
            }),
            ["105", "107", "106"]
        );
        let overdue = numbers(ListQuery {
            overdue: true,
            ..ListQuery::default()
        });
        assert!(overdue.contains(&"106".to_string()), "{overdue:?}");
        assert!(!overdue.contains(&"105".to_string()), "{overdue:?}");
    }

    /// An invoice sent ahead of its date is unpaid on every screen: it isn't
    /// owed yet, so the open filter (the dashboard's rule) leaves it out, but
    /// nobody has paid it either.
    #[test]
    fn an_invoice_dated_after_today_is_not_paid() {
        let session = session("accrual");
        let problems = problems(&session);
        let on = |today: &str, query: &ListQuery| -> Vec<(String, bool)> {
            list(
                session.index(),
                Some(session.book_states()),
                &problems,
                query,
                today,
            )
            .iter()
            .map(|e| {
                let number = e.header.number.as_ref().map(ToString::to_string);
                (number.unwrap_or_default(), e.open)
            })
            .collect()
        };
        let of = |status| ListQuery::default().with_status(status);
        // 106 is dated 2026-08-01 and unpaid.
        let before = "2026-07-31";
        let sent = on(before, &of(ListStatus::Sent));
        assert!(sent.contains(&("106".to_string(), true)), "{sent:?}");
        assert_eq!(on(before, &of(ListStatus::Paid)), []);
        assert_eq!(on(before, &of(ListStatus::Open)), []);
        assert_eq!(on(before, &of(ListStatus::Overdue)), []);
        let doc = session.find("106").expect("106");
        let detail = show(&session, doc, &problems, before).expect("reads");
        assert!(detail.open && !detail.overdue);
        let paid = on("2026-11-17", &of(ListStatus::Paid));
        assert!(paid.contains(&("101".to_string(), false)), "{paid:?}");
    }

    #[test]
    fn show_computes_the_table() {
        let session = session("accrual");
        let problems = problems(&session);
        let doc = session.find("105").expect("105");
        let detail = show(&session, doc, &problems, "2026-11-17").expect("reads");
        let table = detail.table.expect("table");
        assert_eq!(table.total, "$8,350.00");
        let kinds: Vec<&str> = table.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                "item",
                "adjustment",
                "item",
                "adjustment",
                "total",
                "fixed-adjustment",
                "total"
            ]
        );
        assert_eq!(table.rows[1].applies_to, Some(1));
        assert!(table.discrepancies.is_empty());
        assert!(detail.prose_after.contains("## Timesheet"));
        let draft = session.find("108").expect("108");
        let detail = show(&session, draft, &problems, "2026-11-17").expect("reads");
        let deferred = detail.table.expect("table").rows[0]
            .deferral
            .clone()
            .expect("deferred");
        assert_eq!(deferred.target_account, "revenue:saas");
        assert_eq!(deferred.months, Some(12));
        assert_eq!(detail.frontmatter["support_tier"], "gold");
    }

    #[test]
    fn customers_count_their_documents() {
        let session = session("accrual");
        let all = customers(session.index(), Some(session.book_states()));
        let x = all
            .iter()
            .find(|c| c.title == "Customer X")
            .expect("Customer X");
        assert_eq!(x.portal.as_deref(), Some("Coupa"));
        assert_eq!(x.invoices, 3);
        let customer = find_customer(session.index(), "Customer X").expect("found");
        let detail = customer_detail(&session, &customer, &problems(&session), "2026-11-17");
        assert!(detail.contracts.iter().all(|c| c.found.is_some()));
        assert_eq!(detail.documents.len(), 3);
    }

    fn numbers_for(session: &Session, query: &ListQuery) -> Vec<String> {
        let problems = problems(session);
        list(
            session.index(),
            Some(session.book_states()),
            &problems,
            query,
            "2026-11-17",
        )
        .iter()
        .map(|d| {
            d.header
                .number
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
        })
        .collect()
    }

    #[test]
    fn list_filters_by_the_day_money_came_in() {
        // The dashboard's "paid in the last N days": 102 was paid in
        // full on 2026-10-20, $1,000 of 107 came in on 2026-11-05 (still
        // open), 104 on 2026-10-08, 101 on 2026-10-05.
        let session = session("accrual");
        let paid = |from: Option<&str>, to: Option<&str>| {
            numbers_for(
                &session,
                &ListQuery {
                    paid_from: from.map(str::to_string),
                    paid_to: to.map(str::to_string),
                    ..ListQuery::default()
                },
            )
        };
        assert_eq!(paid(Some("2026-10-19"), Some("2026-11-17")), ["107", "102"]);
        assert_eq!(paid(Some("2026-11-05"), Some("2026-11-05")), ["107"]);
        assert_eq!(paid(None, Some("2026-10-08")), ["104", "101"]);
        assert!(paid(Some("2026-11-06"), None).is_empty());
        // Without the books, the `paid:` mirrors say when.
        let problems = problems(&session);
        let mirrored: Vec<String> = list(
            session.index(),
            None,
            &problems,
            &ListQuery {
                paid_from: Some("2026-10-19".into()),
                ..ListQuery::default()
            },
            "2026-11-17",
        )
        .iter()
        .filter_map(|d| d.header.number.as_ref().map(ToString::to_string))
        .collect();
        assert!(mirrored.contains(&"102".to_string()), "{mirrored:?}");
    }

    #[test]
    fn list_filters_by_status_dates_age_and_text() {
        let session = session("accrual");
        let numbers = |query: ListQuery| numbers_for(&session, &query);
        let status = |s: &str| ListQuery::default().with_status(ListStatus::parse(s).expect(s));
        assert_eq!(numbers(status("paid")), ["104", "102", "101"]);
        assert_eq!(numbers(status("draft")), ["108"]);
        assert_eq!(numbers(status("void")), ["103"]);
        assert_eq!(numbers(status("open")), ["105", "107", "106"]);
        assert_eq!(numbers(status("overdue")), ["107", "106"]);
        assert_eq!(
            numbers(status("sent")),
            ["105", "107", "104", "102", "101", "106"]
        );
        assert_eq!(
            numbers(ListQuery {
                from: Some("2026-10-01".into()),
                to: Some("2026-10-31".into()),
                ..ListQuery::default()
            }),
            ["107", "104", "103"]
        );
        let aged = |a: &str| ListQuery {
            aged: Aged::parse(a),
            ..ListQuery::default()
        };
        // On 2026-11-17: 107 was due 11-14 (3 days), 106 08-31 (78 days).
        assert_eq!(numbers(aged("1-30")), ["107"]);
        assert_eq!(numbers(aged("61-90")), ["106"]);
        assert_eq!(numbers(aged("current")), ["105"]);
        assert!(numbers(aged("91+")).is_empty());
        let text = |t: &str| ListQuery {
            text: Some(t.into()),
            ..ListQuery::default()
        };
        // The reference, any case: 108 (draft), 105 (rev. 2) and 104.
        assert_eq!(numbers(text("py75334")), ["108", "105", "104"]);
        assert_eq!(numbers(text(" CONTOSO ")), ["107", "101"]);
        assert_eq!(numbers(text("106")), ["106"]);
        assert_eq!(numbers(text("   ")).len(), 8, "a blank search is no filter");
        // Filters combine.
        assert_eq!(
            numbers(ListQuery {
                filter: ListFilter {
                    customer: Some("Customer X".into()),
                    ..ListFilter::default()
                },
                text: Some("rev".into()),
                ..ListQuery::default()
            }),
            ["105"]
        );
    }

    #[test]
    fn list_sorts_by_any_column() {
        let session = session("accrual");
        let sorted = |sort: &str, dir: SortDir| {
            numbers_for(
                &session,
                &ListQuery {
                    sort: InvoiceSort::parse(sort),
                    dir,
                    ..ListQuery::default()
                },
            )
        };
        assert_eq!(
            sorted("number", SortDir::Asc),
            ["101", "102", "103", "104", "105", "106", "107", "108"]
        );
        assert_eq!(
            sorted("number", SortDir::Desc),
            ["108", "107", "106", "105", "104", "103", "102", "101"]
        );
        // Draft, open, overdue, paid, void; ties newest first.
        assert_eq!(
            sorted("status", SortDir::Asc),
            ["108", "105", "107", "106", "104", "102", "101", "103"]
        );
        assert_eq!(
            sorted("date", SortDir::Asc),
            ["106", "101", "102", "104", "103", "107", "105", "108"]
        );
        // Customer by name, then newest first within one.
        assert_eq!(
            sorted("customer", SortDir::Asc),
            ["107", "101", "108", "105", "104", "102", "103", "106"]
        );
        // Totals by value: each no smaller than the next.
        let index = session.index();
        let totals: Vec<ledgeline_core::Dec> = sorted("total", SortDir::Desc)
            .iter()
            .map(|n| {
                index
                    .docs()
                    .find(|d| d.number() == Some(n.as_str()))
                    .and_then(|d| d.summary.as_ref())
                    .expect("a total")
                    .total
            })
            .collect();
        assert!(totals.windows(2).all(|w| w[0] >= w[1]), "{totals:?}");
        assert_eq!(
            sorted("due", SortDir::Asc).first().map(String::as_str),
            Some("106")
        );
    }

    #[test]
    fn open_pos_show_what_was_invoiced_against_them() {
        let session = session("accrual");
        let customer = find_customer(session.index(), "Customer X").expect("found");
        let detail = customer_detail(&session, &customer, &problems(&session), "2026-11-17");
        let [po] = detail.po_usage.as_slice() else {
            panic!("{:?}", detail.po_usage);
        };
        assert_eq!(po.reference, "PO #PY75334");
        assert_eq!(po.amount.as_deref(), Some("$40,000"));
        assert!(!po.expired);
        // 104 quotes it and is sent; 108 is a draft, 105 quotes "…, rev. 2".
        assert_eq!(po.invoices, ["104"]);
        let total = session
            .index()
            .docs()
            .find(|d| d.number() == Some("104"))
            .and_then(|d| d.summary.as_ref())
            .expect("104's total")
            .clone();
        assert_eq!(po.invoiced.as_deref(), Some(total.total_text.as_str()));
        let money = session.index().money();
        let left = ledgeline_core::Dec::parse("40000", '.')
            .expect("dec")
            .sub(total.total)
            .expect("sub");
        assert_eq!(
            po.remaining.as_deref(),
            Some(money.style(Some("$")).format(left).as_str())
        );
        let later = customer_detail(&session, &customer, &problems(&session), "2027-07-01");
        assert!(later.po_usage[0].expired);
    }

    #[test]
    fn the_fixtures_check_clean_but_for_plan_45s_orphans() {
        let cash = check(&session("cash"));
        assert_eq!(cash.counts, Counts::default(), "{:#?}", cash.problems);
        assert!(cash.documents > 0 && cash.customers > 0);
        // The accrual books' invoices 2001–2004 are booked with no files
        // (fixtures/README.md): warnings, nothing else.
        let accrual = check(&session("accrual"));
        let found: Vec<(ProblemCode, String)> = accrual
            .problems
            .iter()
            .map(|p| (p.code, p.to_string()))
            .collect();
        assert_eq!(
            found,
            ["2001", "2002", "2003", "2004"]
                .iter()
                .zip([136, 277, 329, 347])
                .map(|(n, line)| (
                    ProblemCode::OrphanTransaction,
                    format!(
                        "books.journal:{line}: warning: the books have a booking for invoice {n}, \
                         which has no file (restore or renumber its file, or leave it if another \
                         app booked it)"
                    )
                ))
                .collect::<Vec<_>>()
        );
        assert_eq!(accrual.counts.errors, 0);
    }

    #[test]
    fn config_shows_books_and_invoicer() {
        let session = session("cash");
        let view = config(&session);
        assert_eq!(view.books.basis, Some("cash"));
        assert_eq!(view.invoicer.first_number(), "201");
        let json = serde_json::to_value(&view).expect("json");
        assert_eq!(json["invoicer"]["number-start"], "201");
        assert_eq!(json["invoicer"]["words"]["total"][0], "Total due");
    }
}
