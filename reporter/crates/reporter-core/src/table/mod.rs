//! [`DataTable`]: the one normalised shape every display reads.
//!
//! ```text
//! DataSpec ──Engine──▶ DataTable ──BlockKind──▶ SVG / HTML / markdown
//! ```
//!
//! hledger answers in seven JSON shapes (see `ledgeline_core::hledger::json`);
//! a display should not care which one it got. A `DataTable` is a grid:
//! **columns** (periods, or named value columns for detail reports), **rows**
//! (accounts, pivot values, postings or transactions) whose **cells** are exact
//! mixed amounts, an optional **totals** row, and the **commodity styles**
//! that show the numbers the way the journal writes them.
//!
//! # Contract (what a renderer may rely on)
//!
//! - **Every row has exactly one cell per column** (`row.cells.len() ==
//!   table.columns.len()`), and so does the totals row and every section's
//!   totals. [`Row::total`] and [`Row::average`] are outside the grid.
//! - **Amounts are exact.** A [`Mixed`] holds one [`Quantity`] per commodity,
//!   each a `Dec` read from hledger's `decimalMantissa`/`decimalPlaces`; no
//!   float is ever involved. An empty `Mixed` is zero. The empty commodity
//!   (`""`) is a bare number (a `--count`, timedot hours); a `-%` share
//!   has the commodity `%`.
//! - **Columns are periods or names.** A periodic table's columns all carry a
//!   [`Period`] (`[start, end)`, ISO dates) in time order, so "last column" is
//!   "the latest period" ([`DataTable::last_column`]). A plain `balance` has
//!   one named column; detail tables (register, aregister, print) have named
//!   value columns and put the date and description on [`Row::detail`].
//! - **Budget cells carry a goal.** In a [`TableKind::Budget`] table each
//!   [`Cell::goal`] is the `~` goal for that period (`None`: no goal), and
//!   [`Cell::value`] the actual (hledger's `null` actual reads as zero). Every
//!   other kind has `goal: None` everywhere.
//! - **Sections are contiguous.** In a [`TableKind::Compound`] table each
//!   [`Section`] owns a contiguous range of rows (and those rows name it in
//!   [`Row::section`]); [`DataTable::totals`] is the net row.
//! - **Styles cover what was seen.** [`DataTable::styles`] has the style
//!   hledger reported for each commodity that appears; [`Styles::format`]
//!   falls back to a plain style for one it never saw.
//! - **What hledger was asked to show** is in [`Show`]: whether the row total
//!   and average columns were asked for (`-T`, `-A`; hledger computes both
//!   regardless, and with `-H` the "total" is the last balance) and whether
//!   the grand total was turned off (`-N`).
//! - **What was converted** is in [`DataTable::converted`], for a report at
//!   cost or market value: which commodities its amounts were converted to,
//!   and so which are left over (no cost, no price).
//! - **Text fields.** [`DataTable::fields`] names text columns (an invoice's
//!   number, a due date) shown after the row header; every row, totals and
//!   section totals included, has either no [`Row::fields`] or exactly one
//!   per name. Only Reporter's own commands set them; charts ignore
//!   them.
//! - **Reporter's own kinds.** [`TableKind::Summary`] is a grid of rows
//!   (customers, accounts, metrics) by named or periodic columns, read like
//!   a balance report. [`TableKind::OpenItems`] and [`TableKind::Ledger`]
//!   are detail tables like `aregister`, and may group their rows in
//!   [`Section`]s (an aging bucket, a customer, an account), each with its
//!   totals row; a ledger section may open with a row with no
//!   [`Row::detail`] (the opening balance).

mod build;
mod conversion;
// The oracle's equivalence rule for whole tables (test support).
#[cfg(feature = "oracle")]
pub mod compare;
mod format;
mod group;
mod number_format;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use ledgeline_core::Dec;
use ledgeline_core::model::AmountStyle;

pub use build::TableError;
pub use conversion::{Conversion, Converted};
pub(crate) use format::plain_style;
pub use number_format::number_format;

/// The most cells (rows × columns, totals included) a report block may hold.
/// Past it the block asks the author to narrow the query.
pub const MAX_CELLS: usize = 5_000;

/// Which hledger report the table came from, which decides what its columns
/// and rows mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// `balance` with no interval: one named column.
    Balance,
    /// `balance` with an interval, `--pivot`, `-H`, `--count`, `-T`/`-A`:
    /// one column per period.
    Periodic,
    /// `balance --budget`: periodic, each cell an actual and a goal.
    Budget,
    /// `register`: one row per posting, `Amount` and `Total` columns.
    Register,
    /// `aregister`: one row per transaction, `Change` and `Balance` columns.
    Aregister,
    /// `balancesheet`, `balancesheetequity`, `incomestatement`, `cashflow`:
    /// periodic rows grouped in [`Section`]s, with a net row.
    Compound,
    /// `print`: one row per posting, an `Amount` column.
    Transactions,
    /// A Reporter command's grid (aging and balance summaries, the trial
    /// balance, metrics): rows by named or periodic columns.
    Summary,
    /// A Reporter command's open items (aging and balance detail): one row
    /// per invoice, bill or unapplied credit, the open balance last.
    OpenItems,
    /// Reporter's general ledger: one section per account, one row per
    /// posting, `Amount` and a running `Balance`.
    Ledger,
}

impl TableKind {
    /// Whether its rows are postings or transactions (with [`Row::detail`])
    /// rather than accounts.
    #[must_use]
    pub const fn is_detail(self) -> bool {
        matches!(
            self,
            Self::Register | Self::Aregister | Self::Transactions | Self::OpenItems | Self::Ledger
        )
    }

    /// A lower-case name, as the JSON output writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Balance => "balance",
            Self::Periodic => "periodic",
            Self::Budget => "budget",
            Self::Register => "register",
            Self::Aregister => "aregister",
            Self::Compound => "compound",
            Self::Transactions => "transactions",
            Self::Summary => "summary",
            Self::OpenItems => "open-items",
            Self::Ledger => "ledger",
        }
    }
}

/// A normalised report result. See the [module docs](self) for the contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataTable {
    /// Where it came from.
    pub kind: TableKind,
    /// hledger's own title (compound reports), e.g. `Monthly Balance Sheet …`.
    pub title: Option<String>,
    /// What the row names are: `Account`, the `--pivot` field, or (for
    /// `aregister`) `Other accounts`.
    pub row_header: String,
    /// The names of the text columns after the row header (empty for every
    /// hledger table).
    pub fields: Vec<String>,
    /// The value columns, in order.
    pub columns: Vec<Column>,
    /// The rows, in hledger's order.
    pub rows: Vec<Row>,
    /// Compound reports' sections (empty otherwise).
    pub sections: Vec<Section>,
    /// The grand totals (compound: the net row). `None` for detail tables,
    /// which have none.
    pub totals: Option<Row>,
    /// What hledger was asked to show.
    pub show: Show,
    /// How each commodity is displayed.
    pub styles: Styles,
    /// What a report at cost or market value converted its amounts to, for a
    /// table of several commodities ([`DataTable::with_conversion`]). `None`
    /// when it didn't convert, or nothing says what it converted to.
    pub converted: Option<Converted>,
}

/// The optional parts of a table hledger was asked to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Show {
    /// `-T`: show [`Row::total`] as a column.
    pub row_total: bool,
    /// `-A`: show [`Row::average`] as a column.
    pub row_average: bool,
    /// Not `-N`: show [`DataTable::totals`].
    pub grand_total: bool,
    /// `-t`: a balance report in tree mode, where a parent row's amounts
    /// already include its listed children's. hledger 2's `balance` is flat
    /// by default, and there a parent row holds only its own postings.
    pub tree: bool,
    /// `-H`, `--cumulative` or a balance sheet: a column holds the balance
    /// at the period's end, not what changed in it, so a zero is an amount
    /// too and not a period with nothing in it.
    pub balances: bool,
}

impl Default for Show {
    fn default() -> Self {
        Self {
            row_total: false,
            row_average: false,
            grand_total: true,
            tree: false,
            balances: false,
        }
    }
}

/// One value column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Its heading: `2026-03`, `2026Q2`, `2026`, a start date, or a name
    /// (`Amount`, `Total`, `Change`, `Balance`).
    pub label: String,
    /// The period it covers, for a periodic column.
    pub period: Option<Period>,
    /// Whether its amounts don't add up to anything (what a subscription
    /// typically costs), so that its cell in a total says nothing.
    pub unsummed: bool,
}

/// A report period: `[start, end)`, ISO `YYYY-MM-DD`. Either end may be open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Period {
    /// The first day in it.
    pub start: Option<String>,
    /// The first day after it.
    pub end: Option<String>,
}

/// One row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The full name: an account, a pivot value; for `aregister` the other
    /// accounts joined with `, `. `Total` on a totals row, `Net` on a
    /// compound report's net row.
    pub name: String,
    /// The name as hledger displays it: shortened in tree mode, `(account)`
    /// and `[account]` for virtual postings in `print`.
    pub label: String,
    /// The tree-mode indent, when hledger gave one (plain `balance`).
    pub depth: Option<u32>,
    /// The index of its [`Section`] in a compound table.
    pub section: Option<usize>,
    /// The transaction it belongs to, in detail tables.
    pub detail: Option<Detail>,
    /// One text per [`DataTable::fields`] name, or none.
    pub fields: Vec<String>,
    /// One cell per column.
    pub cells: Vec<Cell>,
    /// The row total (hledger's, even when `-T` wasn't asked for; see
    /// [`Show::row_total`]). `None` where hledger has none.
    pub total: Option<Cell>,
    /// The row average, as [`Row::total`].
    pub average: Option<Cell>,
}

/// The transaction a detail row belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The description (payee and note).
    pub description: String,
    /// The `(code)`, or empty.
    pub code: String,
    /// 0-based, in report order: rows of one transaction share it, so a
    /// renderer can group them (and show the date only on the first).
    pub transaction: usize,
}

/// One cell: an amount, and in a budget table the period's goal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cell {
    /// The amount (a budget's actual).
    pub value: Mixed,
    /// The budget goal; `None` outside budget tables or with no goal.
    pub goal: Option<Mixed>,
}

impl Cell {
    /// A plain amount cell.
    #[must_use]
    pub fn amount(value: Mixed) -> Self {
        Self { value, goal: None }
    }
}

/// A compound report's section (`Assets`, `Revenues`…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Its title.
    pub title: String,
    /// Its rows: `table.rows[rows.clone()]`.
    pub rows: std::ops::Range<usize>,
    /// Its totals row.
    pub totals: Row,
    /// Whether it adds to the net row (`false`: liabilities, expenses).
    pub increases_total: bool,
}

/// One commodity's exact amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quantity {
    /// The symbol; empty for a bare number.
    pub commodity: String,
    /// The exact value.
    pub value: Dec,
}

/// A mixed amount: at most one [`Quantity`] per commodity, in hledger's
/// order. Empty is zero.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Mixed(Vec<Quantity>);

impl Mixed {
    /// Build from quantities, merging repeats of a commodity (hledger never
    /// sends them, but the invariant shouldn't depend on it).
    #[must_use]
    pub fn new(quantities: impl IntoIterator<Item = Quantity>) -> Self {
        let merged = quantities
            .into_iter()
            .fold(Vec::<Quantity>::new(), |mut acc, q| {
                match acc.iter_mut().find(|a| a.commodity == q.commodity) {
                    // Overflow keeps the first value rather than failing a
                    // whole report over a display total.
                    Some(existing) => {
                        existing.value = existing.value.add(q.value).unwrap_or(existing.value);
                    }
                    None => acc.push(q),
                }
                acc
            });
        Self(merged)
    }

    /// The quantities, in order.
    #[must_use]
    pub fn quantities(&self) -> &[Quantity] {
        &self.0
    }

    /// The amount of `commodity` (zero when absent).
    #[must_use]
    pub fn get(&self, commodity: &str) -> Dec {
        self.0
            .iter()
            .find(|q| q.commodity == commodity)
            .map_or(Dec::zero(), |q| q.value)
    }

    /// Whether every quantity is zero (or there are none).
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|q| q.value.is_zero())
    }

    /// The commodities, in order.
    pub fn commodities(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|q| q.commodity.as_str())
    }

    /// The one quantity when there is exactly one commodity.
    #[must_use]
    pub fn single(&self) -> Option<&Quantity> {
        match self.0.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }
}

/// Commodity display styles, by symbol.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Styles(BTreeMap<String, AmountStyle>);

impl Styles {
    /// The style hledger reported for `commodity`.
    #[must_use]
    pub fn get(&self, commodity: &str) -> Option<&AmountStyle> {
        self.0.get(commodity)
    }

    /// Every commodity with a style, sorted.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &AmountStyle)> {
        self.0.iter().map(|(c, s)| (c.as_str(), s))
    }

    /// Record `style` for `commodity` unless one is known already (hledger
    /// styles a commodity the same throughout a report).
    pub fn learn(&mut self, commodity: &str, style: &AmountStyle) {
        if !self.0.contains_key(commodity) {
            self.0.insert(commodity.to_string(), style.clone());
        }
    }
}

impl DataTable {
    /// How many cells it holds: rows × columns, plus row totals and averages
    /// when shown, plus the totals rows. What [`MAX_CELLS`] caps.
    #[must_use]
    pub fn cell_count(&self) -> usize {
        let extra = usize::from(self.show.row_total) + usize::from(self.show.row_average);
        let width = self.columns.len() + extra;
        let rows = self.rows.len() + self.sections.len() + usize::from(self.totals.is_some());
        rows.saturating_mul(width)
    }

    /// Every commodity in the table, in order of first appearance (rows,
    /// then totals).
    #[must_use]
    pub fn commodities(&self) -> Vec<&str> {
        let cells = self
            .rows
            .iter()
            .chain(self.totals.as_ref())
            .flat_map(|row| row.cells.iter().chain(&row.total));
        cells
            .flat_map(|cell| {
                cell.value
                    .commodities()
                    .chain(cell.goal.iter().flat_map(Mixed::commodities))
            })
            .fold(Vec::new(), |mut seen, commodity| {
                if !seen.contains(&commodity) {
                    seen.push(commodity);
                }
                seen
            })
    }

    /// The commodity a single-commodity display shows by default: the first
    /// in the totals row, else the first anywhere. In a report at cost or
    /// market value, the first that amounts were converted to
    /// ([`DataTable::is_shown_commodity`]).
    #[must_use]
    pub fn default_commodity(&self) -> Option<&str> {
        self.totals
            .iter()
            .flat_map(|totals| &totals.cells)
            .flat_map(|cell| cell.value.commodities())
            .find(|c| self.is_shown_commodity(c))
            .or_else(|| {
                self.commodities()
                    .into_iter()
                    .find(|c| self.is_shown_commodity(c))
            })
    }

    /// The index of the last column (the latest period), if any.
    #[must_use]
    pub fn last_column(&self) -> Option<usize> {
        self.columns.len().checked_sub(1)
    }

    /// The index of the column before the last (for "vs previous").
    #[must_use]
    pub fn previous_column(&self) -> Option<usize> {
        self.columns.len().checked_sub(2)
    }

    /// Whether every column is a period (a time series).
    #[must_use]
    pub fn is_periodic(&self) -> bool {
        !self.columns.is_empty() && self.columns.iter().all(|c| c.period.is_some())
    }

    /// The rows of section `index` (empty when there is no such section).
    #[must_use]
    pub fn section_rows(&self, index: usize) -> &[Row] {
        self.sections
            .get(index)
            .and_then(|s| self.rows.get(s.rows.clone()))
            .unwrap_or(&[])
    }

    /// The grand total of column `index` (the totals row's cell).
    #[must_use]
    pub fn column_total(&self, index: usize) -> Option<&Mixed> {
        self.totals
            .as_ref()
            .and_then(|t| t.cells.get(index))
            .map(|c| &c.value)
    }
}

impl Row {
    /// The values of `commodity` across the columns (zero where absent): a
    /// chart series.
    #[must_use]
    pub fn series(&self, commodity: &str) -> Vec<Dec> {
        self.cells.iter().map(|c| c.value.get(commodity)).collect()
    }

    /// The goals of `commodity` across the columns (`None` where a period
    /// has no goal): a budget chart's goal series.
    #[must_use]
    pub fn goal_series(&self, commodity: &str) -> Vec<Option<Dec>> {
        self.cells
            .iter()
            .map(|c| c.goal.as_ref().map(|g| g.get(commodity)))
            .collect()
    }

    /// The cell in column `index`.
    #[must_use]
    pub fn cell(&self, index: usize) -> Option<&Cell> {
        self.cells.get(index)
    }
}
