//! The bill table (ARCHITECTURE §3.3): the first table in an invoice whose
//! header has an amount column.
//!
//! - [`gfm`] parses and writes pipe tables with cell spans.
//! - [`words`] holds the recognized words (`[invoicer.words]`).
//! - [`columns`] maps header text to column roles.
//! - [`money`] reads and writes amounts in the journal's commodity style.
//! - [`books`] parses the books column into an account or a [`Deferral`].
//! - This module classifies rows, does the positional arithmetic, rewrites
//!   computed amounts, and checks hand-written ones.
//!
//! [`Deferral`]: ledgeline_core::accrual::invoice::Deferral

pub mod books;
pub mod columns;
pub mod gfm;
pub mod money;
pub mod words;

use books::{BooksEntry, BooksError};
use columns::{Columns, HeaderProblem, Role};
use gfm::{Edit, Table, WriteError};
use ledgeline_core::Dec;
use money::{MoneyStyle, NumberError, Percent, is_blank, parse_quantity, plain, unbold};
use std::fmt;
use thiserror::Error;
use words::{LabelMatch, Words};

/// A body row's position: its 1-based number in the table, its 1-based line
/// in the document, and its description (for messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRef {
    /// 0-based index into the table's body rows.
    pub index: usize,
    /// 1-based line in the document.
    pub line: usize,
    /// The description cell, as written.
    pub description: String,
}

impl fmt::Display for RowRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let description = plain(&self.description);
        if description.is_empty() {
            write!(f, "row {} (line {})", self.index + 1, self.line)
        } else {
            write!(
                f,
                "row {} \u{201c}{description}\u{201d} (line {})",
                self.index + 1,
                self.line
            )
        }
    }
}

/// What is wrong with one row.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RowProblem {
    /// More cells than the header has columns.
    #[error("it has {found} cells but the header has {expected} columns")]
    TooManyCells {
        /// Cells in the row.
        found: usize,
        /// Columns in the header.
        expected: usize,
    },
    /// A number cell that doesn't read.
    #[error(transparent)]
    Number(#[from] NumberError),
    /// A books cell that doesn't parse.
    #[error(transparent)]
    Books(#[from] BooksError),
    /// A percentage rate with a quantity.
    #[error("a percentage rate makes it an adjustment, which takes no quantity")]
    PercentWithQuantity,
    /// An adjustment with no item or total above it.
    #[error("it is an adjustment, but there is no item or total above it to apply to")]
    NothingToAdjust,
    /// An item with neither `qty × rate` nor a written amount.
    #[error("it has no amount: give it a quantity and a rate, or write the amount")]
    MissingAmount,
}

/// Why a bill table can't be read, computed or written.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TableError {
    /// The header names its columns ambiguously.
    #[error("the bill table's header (line {line}): {problem}")]
    Header {
        /// The header's line.
        line: usize,
        /// What is wrong.
        problem: HeaderProblem,
    },
    /// One row is wrong.
    #[error("{at}: {problem}")]
    Row {
        /// The row.
        at: RowRef,
        /// What is wrong.
        problem: RowProblem,
    },
    /// A cell position outside the table.
    #[error("there is no cell at row {row}, column {col}")]
    NoSuchCell {
        /// 0-based row.
        row: usize,
        /// 0-based column.
        col: usize,
    },
    /// Writing back failed.
    #[error(transparent)]
    Write(#[from] WriteError),
}

/// A catalog key, from the item (SKU) column.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemCode(pub String);

/// How a row is read (ARCHITECTURE §3.3, "Row kinds").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// Every cell blank or `&nbsp;`. No amount.
    Spacer,
    /// A bold total word. The running total of every non-total row above.
    Total,
    /// No quantity and a percentage rate: that percentage of the nearest
    /// item or total above, skipping other adjustments.
    Adjustment(Percent),
    /// No quantity, no rate, and an explicitly signed amount: as written.
    FixedAdjustment,
    /// Everything else: `qty × rate`, or as written.
    Item,
}

impl RowKind {
    /// An adjustment of either kind.
    #[must_use]
    pub fn is_adjustment(self) -> bool {
        matches!(self, Self::Adjustment(_) | Self::FixedAdjustment)
    }

    /// A row an adjustment can apply to.
    #[must_use]
    pub fn is_adjustable(self) -> bool {
        matches!(self, Self::Item | Self::Total)
    }
}

/// The amount cell as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// Blank or `&nbsp;`.
    Blank,
    /// A readable amount.
    Value(Dec),
    /// Text that isn't an amount.
    Unreadable(NumberError),
}

/// One body row, classified and computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluatedRow {
    /// Where it is.
    pub at: RowRef,
    /// How it reads.
    pub kind: RowKind,
    /// Its amount, rounded to the commodity's precision when computed.
    /// `None` for spacers.
    pub amount: Option<Dec>,
    /// Whether the amount is computed (totals, percentage adjustments, and
    /// items with both a quantity and a rate) rather than as written.
    pub computed: bool,
    /// For an adjustment: the index of the item or total row it applies to.
    pub applies_to: Option<usize>,
    /// The books cell.
    pub books: Option<BooksEntry>,
    /// The item (catalog) code.
    pub item: Option<ItemCode>,
    /// The amount cell as written.
    pub written: Written,
}

/// A row that computes, but probably not the way its writer meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowWarning {
    /// A bold label with a total word in it (`**Total for March**`) whose
    /// amount isn't the sum above it, so it is read as an item and counted
    /// in the total.
    LooksLikeTotal {
        /// The row.
        at: RowRef,
    },
    /// A bold row read as an item whose amount is exactly the sum of the
    /// rows above it: a total the table doesn't recognize, counted twice.
    RepeatsTheSum {
        /// The row.
        at: RowRef,
    },
    /// A deposit row (`Less deposit …`) written with a `+`, which adds the
    /// deposit to the total instead of taking it off.
    DepositAdds {
        /// The row.
        at: RowRef,
    },
}

impl RowWarning {
    /// The row warned about.
    #[must_use]
    pub fn at(&self) -> &RowRef {
        match self {
            Self::LooksLikeTotal { at } | Self::RepeatsTheSum { at } | Self::DepositAdds { at } => {
                at
            }
        }
    }
}

impl fmt::Display for RowWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LooksLikeTotal { at } => write!(
                f,
                "{at} is bold and reads like a total, but its amount isn't the sum above it, so it \
                 is billed as an item; if it is a total, label it with a total word alone \
                 (\u{201c}Total\u{201d}, \u{201c}Subtotal\u{201d})"
            ),
            Self::RepeatsTheSum { at } => write!(
                f,
                "{at} is bold and its amount is the sum of the rows above it, but it is billed as \
                 an item, which counts that sum twice; if it is a total, label it with a total \
                 word (\u{201c}Total\u{201d}, \u{201c}Subtotal\u{201d})"
            ),
            Self::DepositAdds { at } => write!(
                f,
                "{at} is a deposit written with a +, so it adds to the total; a deposit taken \
                 off is written without a sign or with a -"
            ),
        }
    }
}

/// A whole table, computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    /// Every body row, in order.
    pub rows: Vec<EvaluatedRow>,
    /// The last total row's index, when there is a total row.
    pub final_total: Option<usize>,
    /// The amount due: the last total row's amount, or the sum of every
    /// non-total row when there is no total row.
    pub total: Dec,
    /// Rows that compute but probably aren't what was meant.
    pub warnings: Vec<RowWarning>,
}

/// One amount cell rewritten by [`BillTable::recompute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellChange {
    /// The row.
    pub at: RowRef,
    /// 0-based column.
    pub col: usize,
    /// The text before.
    pub before: String,
    /// The text after.
    pub after: String,
}

/// A written amount that disagrees with the table's arithmetic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discrepancy {
    /// The row.
    pub at: RowRef,
    /// The amount as written (empty when blank).
    pub written: String,
    /// What the arithmetic gives, as the table would write it.
    pub expected: String,
}

impl fmt::Display for Discrepancy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if is_blank(&self.written) {
            write!(
                f,
                "{}: the amount is blank; it should be {}",
                self.at, self.expected
            )
        } else {
            write!(
                f,
                "{}: the amount says {}, but the arithmetic gives {}",
                self.at, self.written, self.expected
            )
        }
    }
}

/// The result of [`BillTable::recompute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalc {
    /// The table with every computed amount written.
    pub table: BillTable,
    /// The computation.
    pub evaluation: Evaluation,
    /// The cells that changed. Empty when the table already agreed.
    pub changes: Vec<CellChange>,
}

/// A bill table: a pipe table with its columns recognized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillTable {
    table: Table,
    columns: Columns,
}

/// Running state of [`BillTable::evaluate`]'s fold.
struct Running {
    rows: Vec<EvaluatedRow>,
    sum: Dec,
    warnings: Vec<RowWarning>,
}

impl BillTable {
    /// The bill table among `markdown`'s tables: the first whose header has
    /// an amount column. `Ok(None)` when there is none.
    ///
    /// # Errors
    /// [`TableError`] when that table's header is ambiguous or a row has more
    /// cells than the header.
    pub fn find(markdown: &str, words: &Words) -> Result<Option<Self>, TableError> {
        gfm::tables(markdown)
            .into_iter()
            .map(|table| Self::from_table(table, words))
            .find(|found| !matches!(found, Ok(None)))
            .unwrap_or(Ok(None))
    }

    /// `table` as a bill table, or `Ok(None)` when it has no amount column.
    /// A table missing its delimiter row gets one aligned by role (numbers
    /// right, the rest left) for when it is written.
    ///
    /// # Errors
    /// As [`BillTable::find`].
    pub fn from_table(table: Table, words: &Words) -> Result<Option<Self>, TableError> {
        let header_line = table.source.as_ref().map_or(1, |map| map.first_line);
        let Some(columns) = Columns::recognize(&table.grid.header, words).map_err(|problem| {
            TableError::Header {
                line: header_line,
                problem,
            }
        })?
        else {
            return Ok(None);
        };
        let width = table.grid.header.len();
        let bill = Self {
            columns: columns.clone(),
            table: table.clone(),
        };
        if let Some((index, row)) = table
            .grid
            .rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.iter().skip(width).any(|cell| !is_blank(cell)))
        {
            return Err(bill.row_error(
                index,
                RowProblem::TooManyCells {
                    found: row.len(),
                    expected: width,
                },
            ));
        }
        let alignments = if table.layout.had_delimiter {
            table.grid.alignments
        } else {
            columns
                .roles()
                .iter()
                .map(|r| r.default_alignment())
                .collect()
        };
        let rows = table
            .grid
            .rows
            .into_iter()
            .map(|row| row.into_iter().take(width).collect())
            .collect();
        Ok(Some(Self {
            table: Table {
                grid: gfm::Grid {
                    alignments,
                    rows,
                    ..table.grid
                },
                ..table
            },
            columns,
        }))
    }

    /// The underlying pipe table.
    #[must_use]
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// The recognized columns.
    #[must_use]
    pub fn columns(&self) -> &Columns {
        &self.columns
    }

    /// The table, written aligned.
    #[must_use]
    pub fn render(&self) -> String {
        self.table.render()
    }

    /// Where body row `index` is.
    #[must_use]
    pub fn row_ref(&self, index: usize) -> RowRef {
        let line = self.table.source.as_ref().map_or(index + 3, |map| {
            map.row_line(index, self.table.layout.had_delimiter)
        });
        RowRef {
            index,
            line,
            description: self.cell(index, Role::Description).to_string(),
        }
    }

    fn row_error(&self, index: usize, problem: RowProblem) -> TableError {
        TableError::Row {
            at: self.row_ref(index),
            problem,
        }
    }

    /// Body row `row`'s cell in the `role` column; empty when the table has
    /// no such column.
    #[must_use]
    pub fn cell(&self, row: usize, role: Role) -> &str {
        self.columns
            .find(role)
            .and_then(|col| self.table.grid.rows.get(row)?.get(col))
            .map_or("", String::as_str)
    }

    /// The commodity the table's money is written in: the symbol on the
    /// first rate or amount cell that has one.
    #[must_use]
    pub fn commodity(&self) -> Option<String> {
        let money_cols: Vec<usize> = [Role::Rate, Role::Amount]
            .iter()
            .filter_map(|role| self.columns.find(*role))
            .collect();
        self.table.grid.rows.iter().find_map(|row| {
            money_cols.iter().find_map(|col| {
                let text = plain(row.get(*col)?);
                // Money has digits: a `**Total due**` label in the rate
                // column is not a commodity.
                if text.ends_with('%') || !text.chars().any(|c| c.is_ascii_digit()) {
                    return None;
                }
                let symbolic = |c: char| {
                    !(c.is_ascii_digit() || c.is_whitespace() || "-+.,'_\u{2212}".contains(c))
                };
                let body = text.trim_start_matches(['-', '+', '\u{2212}']);
                let lead: String = body.chars().take_while(|c| symbolic(*c)).collect();
                let trail: String = {
                    let rev: String = body.chars().rev().take_while(|c| symbolic(*c)).collect();
                    rev.chars().rev().collect()
                };
                [lead, trail]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .map(|s| s.trim().to_string())
            })
        })
    }

    /// Classify and compute every row.
    ///
    /// # Errors
    /// [`TableError::Row`] for the first row that can't be read or computed.
    pub fn evaluate(&self, words: &Words, money: &MoneyStyle) -> Result<Evaluation, TableError> {
        let start = Running {
            rows: Vec::with_capacity(self.table.grid.rows.len()),
            sum: Dec::zero(),
            warnings: Vec::new(),
        };
        let done = (0..self.table.grid.rows.len()).try_fold(start, |running, index| {
            let (row, warning) = self
                .evaluate_row(index, &running.rows, running.sum, words, money)
                .map_err(|problem| self.row_error(index, problem))?;
            let mut warnings = running.warnings;
            warnings.extend(warning);
            let sum = match (row.kind, row.amount) {
                (RowKind::Total | RowKind::Spacer, _) | (_, None) => running.sum,
                (_, Some(amount)) => running
                    .sum
                    .add(amount)
                    .map_err(|_| self.row_error(index, NumberError::Overflow.into()))?,
            };
            let mut rows = running.rows;
            rows.push(row);
            Ok::<_, TableError>(Running {
                rows,
                sum,
                warnings,
            })
        })?;
        let final_total = done.rows.iter().rposition(|row| row.kind == RowKind::Total);
        let total = final_total
            .and_then(|i| done.rows[i].amount)
            .unwrap_or(done.sum);
        Ok(Evaluation {
            rows: done.rows,
            final_total,
            total,
            warnings: done.warnings,
        })
    }

    /// One row, and a warning when it computes but probably isn't what was
    /// meant.
    fn evaluate_row(
        &self,
        index: usize,
        above: &[EvaluatedRow],
        running: Dec,
        words: &Words,
        money: &MoneyStyle,
    ) -> Result<(EvaluatedRow, Option<RowWarning>), RowProblem> {
        let cells = &self.table.grid.rows[index];
        let get = |role| self.cell(index, role);
        let mark = money.decimal_mark();
        let amount_text = get(Role::Amount);
        let parsed = (!is_blank(amount_text)).then(|| money.parse(amount_text));
        let signed = matches!(parsed, Some(Ok(w)) if w.signed);
        let written = match parsed {
            None => Written::Blank,
            Some(Ok(w)) => Written::Value(w.value),
            Some(Err(error)) => Written::Unreadable(error),
        };
        let books = BooksEntry::parse(get(Role::Books))?;
        let item = Some(plain(get(Role::Item)))
            .filter(|code| !code.is_empty())
            .map(|code| ItemCode(code.to_string()));
        let row = |kind, amount, computed, applies_to| EvaluatedRow {
            at: self.row_ref(index),
            kind,
            amount,
            computed,
            applies_to,
            books: books.clone(),
            item: item.clone(),
            written: written.clone(),
        };

        if cells.iter().all(|cell| is_blank(cell)) {
            return Ok((row(RowKind::Spacer, None, false, None), None));
        }
        // The bold labels outside the amount and books columns (a total's
        // label may sit in the description, quantity or rate column).
        let bold_label = cells
            .iter()
            .enumerate()
            .filter(|(col, _)| !matches!(self.columns.role(*col), Role::Amount | Role::Books))
            .filter_map(|(_, cell)| unbold(cell.trim()))
            .filter_map(|label| words.total_label(label).map(|found| (label, found)))
            .min_by_key(|(_, found)| *found != LabelMatch::Exact);
        let quantity_text = get(Role::Quantity);
        let rate_text = get(Role::Rate);
        match bold_label {
            Some((_, LabelMatch::Exact)) => {
                return Ok((row(RowKind::Total, Some(running), true, None), None));
            }
            // `**Total for March**` with nothing to compute is a total when
            // its amount is blank or is the sum above it. Anything else is
            // read as an item, with a warning: a hand-written figure is
            // never silently replaced by the sum.
            Some((label, LabelMatch::Contains))
                if is_blank(quantity_text)
                    && (is_blank(rate_text) || plain(rate_text) == label)
                    && (matches!(written, Written::Blank)
                        || matches!(written, Written::Value(v) if v == running)) =>
            {
                return Ok((row(RowKind::Total, Some(running), true, None), None));
            }
            _ => {}
        }

        let quantity = Some(quantity_text)
            .filter(|text| !is_blank(text))
            .map(|text| parse_quantity(text, mark))
            .transpose()?;
        let percent = Percent::parse(rate_text, mark).transpose()?;
        let target = above.iter().rposition(|r| r.kind.is_adjustable());
        // A hand-written amount, rounded to the commodity's precision. More
        // places than that (`$10.005`) can't be booked, and left as written
        // they made a total that never matched its own rewritten cell;
        // rounded, the row is marked computed so recalc writes the rounded
        // amount back and the check reports it until then.
        let written_value = || match &written {
            Written::Value(value) => {
                let rounded = money.round(*value)?;
                Ok((rounded, rounded != *value))
            }
            Written::Blank => Err(RowProblem::MissingAmount),
            Written::Unreadable(error) => Err(error.clone().into()),
        };
        let is_deposit = words.is_deposit_label(plain(get(Role::Description)));

        let evaluated = match (quantity, percent) {
            (None, Some(percent)) => {
                let target = target.ok_or(RowProblem::NothingToAdjust)?;
                let base = above[target].amount.unwrap_or_else(Dec::zero);
                let amount = base
                    .mul(percent.fraction())
                    .map_err(NumberError::from)
                    .and_then(|value| money.round(value))?;
                row(
                    RowKind::Adjustment(percent),
                    Some(amount),
                    true,
                    Some(target),
                )
            }
            (Some(_), Some(_)) => return Err(RowProblem::PercentWithQuantity),
            (None, None) if is_blank(rate_text) && signed => {
                let (amount, rounded) = written_value()?;
                row(RowKind::FixedAdjustment, Some(amount), rounded, target)
            }
            // `Less deposit (Invoice 104) | | | $8,350`: a deposit row takes
            // the deposit off whether or not the minus was written. Computed,
            // so recalc writes the minus in.
            (None, None) if is_blank(rate_text) && is_deposit => {
                let (amount, _) = written_value()?;
                let off = if amount.mantissa > 0 {
                    amount.neg().map_err(NumberError::from)?
                } else {
                    amount
                };
                row(RowKind::FixedAdjustment, Some(off), true, target)
            }
            (Some(quantity), None) if !is_blank(rate_text) => {
                let rate = money.parse(rate_text)?.value;
                let amount = quantity.times(rate).and_then(|value| money.round(value))?;
                row(RowKind::Item, Some(amount), true, None)
            }
            (_, None) => {
                // A rate with no quantity must still be money.
                if !is_blank(rate_text) {
                    money.parse(rate_text)?;
                }
                let (amount, rounded) = written_value()?;
                row(RowKind::Item, Some(amount), rounded, None)
            }
        };
        let at = || self.row_ref(index);
        let warning = match (&evaluated, bold_label) {
            (
                EvaluatedRow {
                    kind: RowKind::Item | RowKind::FixedAdjustment,
                    ..
                },
                Some(_),
            ) => Some(RowWarning::LooksLikeTotal { at: at() }),
            (
                EvaluatedRow {
                    kind: RowKind::Item,
                    computed: false,
                    amount: Some(amount),
                    ..
                },
                None,
            ) if !running.is_zero()
                && *amount == running
                && cells.iter().any(|cell| unbold(cell.trim()).is_some()) =>
            {
                Some(RowWarning::RepeatsTheSum { at: at() })
            }
            (
                EvaluatedRow {
                    amount: Some(amount),
                    ..
                },
                _,
            ) if is_deposit && amount.mantissa > 0 => Some(RowWarning::DepositAdds { at: at() }),
            _ => None,
        };
        Ok((evaluated, warning))
    }

    /// Every computed amount, written where the table disagrees with it.
    /// Totals are written bold. A cell whose value already matches keeps its
    /// text (`$8,000` stays `$8,000` under a two-place style).
    ///
    /// # Errors
    /// As [`BillTable::evaluate`].
    pub fn recompute(&self, words: &Words, money: &MoneyStyle) -> Result<Recalc, TableError> {
        let evaluation = self.evaluate(words, money)?;
        let col = self.columns.find(Role::Amount).unwrap_or(0);
        let changes: Vec<CellChange> = evaluation
            .rows
            .iter()
            .filter(|row| row.computed)
            .filter_map(|row| {
                let expected = row.amount?;
                if row.written == Written::Value(expected) {
                    return None;
                }
                let text = money.format(expected);
                let after = if row.kind == RowKind::Total {
                    format!("**{text}**")
                } else {
                    text
                };
                Some(CellChange {
                    at: row.at.clone(),
                    col,
                    before: self.cell(row.at.index, Role::Amount).to_string(),
                    after,
                })
            })
            .collect();
        let table = self.with_cells(
            &changes
                .iter()
                .map(|c| (c.at.index, c.col, c.after.as_str()))
                .collect::<Vec<_>>(),
        )?;
        Ok(Recalc {
            table,
            evaluation,
            changes,
        })
    }

    /// Report every written amount that disagrees with the arithmetic,
    /// changing nothing.
    ///
    /// # Errors
    /// As [`BillTable::evaluate`].
    pub fn check(&self, words: &Words, money: &MoneyStyle) -> Result<Vec<Discrepancy>, TableError> {
        Ok(self
            .recompute(words, money)?
            .changes
            .into_iter()
            .map(|change| Discrepancy {
                at: change.at,
                written: change.before,
                expected: change.after,
            })
            .collect())
    }

    /// The table with body cell `(row, col)` set to `text`.
    ///
    /// # Errors
    /// [`TableError::NoSuchCell`] outside the table.
    pub fn with_cell(&self, row: usize, col: usize, text: &str) -> Result<Self, TableError> {
        self.with_cells(&[(row, col, text)])
    }

    /// The table with several body cells set, in one pass.
    ///
    /// # Errors
    /// [`TableError::NoSuchCell`] outside the table.
    pub fn with_cells(&self, cells: &[(usize, usize, &str)]) -> Result<Self, TableError> {
        let grid = &self.table.grid;
        if let Some((row, col, _)) = cells
            .iter()
            .find(|(row, col, _)| *row >= grid.rows.len() || *col >= grid.header.len())
        {
            return Err(TableError::NoSuchCell {
                row: *row,
                col: *col,
            });
        }
        let rows = grid
            .rows
            .iter()
            .enumerate()
            .map(|(r, row)| {
                row.iter()
                    .enumerate()
                    .map(|(c, cell)| {
                        cells
                            .iter()
                            .rev()
                            .find(|(row, col, _)| *row == r && *col == c)
                            .map_or_else(|| cell.clone(), |(_, _, text)| gfm::escape_cell(text))
                    })
                    .collect()
            })
            .collect();
        Ok(Self {
            table: Table {
                grid: gfm::Grid {
                    rows,
                    ..grid.clone()
                },
                ..self.table.clone()
            },
            columns: self.columns.clone(),
        })
    }

    /// Splices turning the source this table was parsed from into this
    /// table, verified by re-parsing. Empty when nothing changes.
    ///
    /// # Errors
    /// [`TableError::Write`].
    pub fn edits(&self, source: &str) -> Result<Vec<Edit>, TableError> {
        Ok(self.table.edits(source)?)
    }
}

/// Recompute the bill table in `markdown`. `Ok(None)` when there is no bill
/// table or every amount already agrees; otherwise the new document, with
/// only the table's changed lines rewritten.
///
/// # Errors
/// [`TableError`] from finding, computing or writing the table.
pub fn recalc_markdown(
    markdown: &str,
    words: &Words,
    money: &MoneyStyle,
) -> Result<Option<String>, TableError> {
    let Some(table) = BillTable::find(markdown, words)? else {
        return Ok(None);
    };
    let recalc = table.recompute(words, money)?;
    if recalc.changes.is_empty() {
        return Ok(None);
    }
    let edits = recalc.table.edits(markdown)?;
    Ok(Some(gfm::apply_edits(markdown, &edits)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::bill_hours;
    use ledgeline_core::time::TimeQty;

    fn journal_money(directive: &str, commodity: &str) -> MoneyStyle {
        let journal = ledgeline_core::parse_journal(&format!("{directive}\n"), "books.journal")
            .expect("journal parses");
        MoneyStyle::of_journal(&journal, commodity)
    }

    fn usd() -> MoneyStyle {
        journal_money("commodity $1,000.00", "$")
    }

    fn eur() -> MoneyStyle {
        journal_money("commodity 1.000,00 €", "€")
    }

    fn table(rows: &[&str]) -> BillTable {
        let markdown = format!(
            "| Description | Qty | Rate | Amount |\n|:--|--:|--:|--:|\n{}\n",
            rows.join("\n")
        );
        BillTable::find(&markdown, &Words::default())
            .expect("reads")
            .expect("has a bill table")
    }

    fn evaluate(rows: &[&str], money: &MoneyStyle) -> Result<Evaluation, TableError> {
        table(rows).evaluate(&Words::default(), money)
    }

    fn kinds(evaluation: &Evaluation) -> Vec<RowKind> {
        evaluation.rows.iter().map(|row| row.kind).collect()
    }

    fn row_problem(result: Result<Evaluation, TableError>) -> RowProblem {
        match result {
            Err(TableError::Row { problem, .. }) => problem,
            other => panic!("expected a row problem, got {other:?}"),
        }
    }

    #[test]
    fn decimal_comma_quantities_read_in_the_tables_mark() {
        let evaluation = evaluate(
            &[
                "| Design | 0,5 | 100,00 € | |",
                "| Build | 1.250,5 | 2,00 € | |",
            ],
            &eur(),
        )
        .expect("evaluates");
        let amounts: Vec<Option<Dec>> = evaluation.rows.iter().map(|r| r.amount).collect();
        assert_eq!(
            amounts,
            [Some(Dec::new(5000, 2)), Some(Dec::new(250_100, 2))]
        );
        assert_eq!(evaluation.total, Dec::new(255_100, 2));
    }

    #[test]
    fn a_quantity_in_the_other_mark_is_refused_not_multiplied() {
        // `0.5` in a `,` table used to read as 5, and `1,5` in a `.` table
        // as 15: ten times the bill.
        for (row, money) in [
            ("| Design | 0.5 | 100,00 € | |", eur()),
            ("| Design | 1,5 | $100 | |", usd()),
        ] {
            let problem = row_problem(evaluate(&[row], &money));
            assert!(
                matches!(problem, RowProblem::Number(NumberError::Ambiguous { .. })),
                "{row}: {problem:?}"
            );
            assert!(problem.to_string().contains("did you mean"), "{problem}");
        }
        // Percentages and money too.
        let problem = row_problem(evaluate(
            &["| Design | 1 | $100 | |", "| Tax | | 8,5% | |"],
            &usd(),
        ));
        assert!(matches!(
            problem,
            RowProblem::Number(NumberError::Ambiguous { .. })
        ));
        let problem = row_problem(evaluate(&["| Design | | | $2,99 |"], &usd()));
        assert!(matches!(
            problem,
            RowProblem::Number(NumberError::Ambiguous { .. })
        ));
        // Well-formed thousands still read.
        let evaluation = evaluate(&["| Design | 1,500 | $2 | |"], &usd()).expect("evaluates");
        assert_eq!(evaluation.total, Dec::new(300_000, 2));
    }

    #[test]
    fn total_labels_with_colons_notes_and_grand_are_totals() {
        for label in [
            "**Total:**",
            "**Grand total**",
            "**Total (USD)**",
            "**Total due:**",
        ] {
            let evaluation = evaluate(
                &[
                    "| Design | 2 | $100 | |",
                    "| Build | 1 | $50 | |",
                    &format!("| {label} | | | $250.00 |"),
                ],
                &usd(),
            )
            .expect("evaluates");
            assert_eq!(evaluation.rows[2].kind, RowKind::Total, "{label}");
            assert_eq!(
                evaluation.total,
                Dec::new(25_000, 2),
                "{label}: not doubled"
            );
            assert!(evaluation.warnings.is_empty(), "{label}");
        }
    }

    #[test]
    fn a_longer_bold_total_label_is_a_total_only_when_it_is_the_sum() {
        let rows = |amount: &str| {
            evaluate(
                &[
                    "| Design | 2 | $100 | |",
                    &format!("| **Total for March** | | | {amount} |"),
                ],
                &usd(),
            )
            .expect("evaluates")
        };
        for amount in ["$200.00", ""] {
            let evaluation = rows(amount);
            assert_eq!(
                kinds(&evaluation),
                [RowKind::Item, RowKind::Total],
                "{amount:?}"
            );
            assert_eq!(evaluation.total, Dec::new(20_000, 2));
        }
        // A different figure is never silently replaced: billed as written,
        // with a warning.
        let evaluation = rows("$150.00");
        assert_eq!(kinds(&evaluation), [RowKind::Item, RowKind::Item]);
        assert!(matches!(
            evaluation.warnings.as_slice(),
            [RowWarning::LooksLikeTotal { at }] if at.index == 1
        ));
    }

    #[test]
    fn a_bold_item_repeating_the_sum_is_warned_about() {
        let evaluation = evaluate(
            &[
                "| Design | 2 | $100 | |",
                "| Build | 1 | $50 | |",
                "| **Amount payable** | | | **$250.00** |",
            ],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(evaluation.rows[2].kind, RowKind::Item);
        assert!(matches!(
            evaluation.warnings.as_slice(),
            [RowWarning::RepeatsTheSum { at }] if at.index == 2
        ));
        // A plain item equal to the sum by chance is not bold: no warning.
        let evaluation = evaluate(
            &["| Design | 2 | $100 | |", "| Hosting | | | $200.00 |"],
            &usd(),
        )
        .expect("evaluates");
        assert!(evaluation.warnings.is_empty());
    }

    #[test]
    fn a_deposit_without_a_minus_is_taken_off() {
        let rows = |amount: &str| {
            evaluate(
                &[
                    "| Design | 10 | $100 | |",
                    &format!("| Less deposit (Invoice 104) | | | {amount} |"),
                    "| **Total due** | | | |",
                ],
                &usd(),
            )
            .expect("evaluates")
        };
        for amount in ["$400", "-$400"] {
            let evaluation = rows(amount);
            assert_eq!(
                evaluation.rows[1].kind,
                RowKind::FixedAdjustment,
                "{amount}"
            );
            assert_eq!(
                evaluation.rows[1].amount,
                Some(Dec::new(-400, 0)),
                "{amount}"
            );
            assert_eq!(evaluation.total, Dec::new(600, 0), "{amount}");
            assert!(evaluation.warnings.is_empty(), "{amount}");
        }
        // Recalc writes the minus in.
        let recalc = table(&[
            "| Design | 10 | $100 | |",
            "| Less deposit (Invoice 104) | | | $400 |",
        ])
        .recompute(&Words::default(), &usd())
        .expect("recomputes");
        assert!(
            recalc
                .changes
                .iter()
                .any(|c| c.at.index == 1 && c.after == "-$400.00"),
            "{:?}",
            recalc.changes
        );
        // An explicit plus is respected, and warned about.
        let evaluation = rows("+$400");
        assert_eq!(evaluation.total, Dec::new(1400, 0));
        assert!(matches!(
            evaluation.warnings.as_slice(),
            [RowWarning::DepositAdds { .. }]
        ));
    }

    #[test]
    fn over_precise_written_amounts_round_and_recalc_clears_them() {
        let rows = ["| Hosting | | | $10.005 |", "| **Total** | | | $10.01 |"];
        let evaluation = evaluate(&rows, &usd()).expect("evaluates");
        assert_eq!(evaluation.rows[0].amount, Some(Dec::new(1001, 2)));
        assert!(evaluation.rows[0].computed);
        assert_eq!(evaluation.total, Dec::new(1001, 2));
        // The check reports the over-precise cell, recalc rewrites it, and
        // then the table agrees with itself.
        let recalc = table(&rows)
            .recompute(&Words::default(), &usd())
            .expect("recomputes");
        let changed: Vec<(usize, &str)> = recalc
            .changes
            .iter()
            .map(|c| (c.at.index, c.after.as_str()))
            .collect();
        // The total already says $10.01; it used to compute $10.005 and
        // report a disagreement no recalc could clear.
        assert_eq!(changed, [(0, "$10.01")]);
        let again = recalc
            .table
            .recompute(&Words::default(), &usd())
            .expect("recomputes");
        assert!(again.changes.is_empty(), "{:?}", again.changes);
        // Trailing zeros are not extra precision.
        let evaluation = evaluate(&["| Hosting | | | $10.000 |"], &usd()).expect("evaluates");
        assert!(!evaluation.rows[0].computed);
    }

    #[test]
    fn hours_and_minutes_quantities_bill_exactly() {
        let evaluation = evaluate(
            &[
                "| Consulting | 0:50 | $300 | |",
                "| Support | 1:02:30 | $120 | |",
            ],
            &usd(),
        )
        .expect("evaluates");
        let amounts: Vec<Option<Dec>> = evaluation.rows.iter().map(|r| r.amount).collect();
        // 50 min at $300/h is $250.00, not 0.83 × 300 = $249.00.
        assert_eq!(
            amounts,
            [Some(Dec::new(25_000, 2)), Some(Dec::new(12_500, 2))]
        );
        for bad in ["0:5", "0:60", "1:00:75", ":30", "1:2:3:4"] {
            let problem = row_problem(evaluate(&[&format!("| X | {bad} | $1 | |")], &usd()));
            assert!(
                matches!(problem, RowProblem::Number(NumberError::NotNumber(_))),
                "{bad}"
            );
        }
    }

    /// A time invoice for books that write `1.000,00 €`: the hours are written
    /// in the table's decimal mark (or as exact `H:MM`), read back as the
    /// same time, and priced exactly.
    #[test]
    fn a_time_invoice_round_trips_through_decimal_comma_books() {
        let money = eur();
        let mark = money.decimal_mark();
        let rows: Vec<(TimeQty, &str)> = vec![
            (TimeQty::from_minutes(90), "1,50"),
            (TimeQty::from_minutes(50), "0:50"),
            (TimeQty::from_minutes(6), "0,10"),
            (TimeQty::from_seconds(45), "0:00:45"),
        ];
        let written: Vec<String> = rows.iter().map(|(q, _)| bill_hours(*q, mark)).collect();
        assert_eq!(
            written,
            rows.iter()
                .map(|(_, text)| (*text).to_string())
                .collect::<Vec<_>>()
        );
        let lines: Vec<String> = written
            .iter()
            .map(|hours| format!("| Consulting | {hours} | 300,00 € | |"))
            .collect();
        let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let evaluation = evaluate(&line_refs, &money).expect("evaluates");
        let amounts: Vec<Option<Dec>> = evaluation.rows.iter().map(|r| r.amount).collect();
        assert_eq!(
            amounts,
            [
                Some(Dec::new(45_000, 2)),
                Some(Dec::new(25_000, 2)),
                Some(Dec::new(3_000, 2)),
                Some(Dec::new(375, 2)),
            ]
        );
        // Written back in the books' style, the amounts read as themselves.
        let recalc = table(&line_refs)
            .recompute(&Words::default(), &money)
            .expect("recomputes");
        assert_eq!(recalc.changes[0].after, "450,00 €");
        let again = recalc
            .table
            .recompute(&Words::default(), &money)
            .expect("recomputes");
        assert!(again.changes.is_empty());
    }

    // ---- Header detection ----

    fn found(markdown: &str) -> Result<Option<BillTable>, TableError> {
        BillTable::find(markdown, &Words::default())
    }

    #[test]
    fn the_bill_table_is_the_first_with_an_amount_column() {
        let markdown = "\
| Contact | Email |
|:--|:--|
| Ann | ann@example.com |

| Service | Hours | Price | Total |
|:--|--:|--:|--:|
| Design | 2 | $100 | |

| Description | Amount |
|:--|--:|
| Other | $1 |
";
        let bill = found(markdown).expect("reads").expect("has a bill table");
        assert_eq!(
            bill.columns().roles(),
            [Role::Description, Role::Quantity, Role::Rate, Role::Amount]
        );
        assert_eq!(bill.cell(0, Role::Description), "Design");
        // Header words are matched case and markup aside.
        let bill = found(
            "| **item** | qty | UNIT PRICE | Line total |\n|--|--|--|--|\n| A | 1 | $2 | |\n",
        )
        .expect("reads")
        .expect("bill table");
        assert_eq!(
            bill.columns().roles(),
            [Role::Description, Role::Quantity, Role::Rate, Role::Amount]
        );
    }

    #[test]
    fn no_amount_column_is_no_bill_table() {
        assert_eq!(found("No tables here.\n").expect("reads"), None);
        assert_eq!(
            found("| Description | Qty |\n|:--|--:|\n| Design | 2 |\n").expect("reads"),
            None
        );
    }

    #[test]
    fn an_ambiguous_header_is_refused_with_its_line() {
        let err =
            found("Intro\n\n| Description | Amount | Total |\n|:--|--:|--:|\n| A | $1 | $1 |\n")
                .expect_err("two amount columns");
        match err {
            TableError::Header {
                line,
                problem: HeaderProblem::Duplicate { first, second, .. },
            } => {
                assert_eq!(line, 3);
                assert_eq!((first.as_str(), second.as_str()), ("Amount", "Total"));
            }
            other => panic!("{other:?}"),
        }
        let err = found("| Qty | Amount |\n|--|--|\n| 1 | $1 |\n").expect_err("no description");
        assert!(matches!(
            err,
            TableError::Header {
                problem: HeaderProblem::NoDescription,
                ..
            }
        ));
    }

    #[test]
    fn the_last_italic_column_is_the_books_column() {
        let bill = found(
            "| Description | Amount | *Account* |\n|:--|--:|:--|\n| Work | $10.00 | revenue:projects |\n",
        )
        .expect("reads")
        .expect("bill table");
        assert_eq!(
            bill.columns().roles(),
            [Role::Description, Role::Amount, Role::Books]
        );
        let evaluation = bill.evaluate(&Words::default(), &usd()).expect("evaluates");
        assert_eq!(
            evaluation.rows[0]
                .books
                .as_ref()
                .map(|b| b.account().as_str().to_string()),
            Some("revenue:projects".to_string())
        );
    }

    #[test]
    fn a_table_without_a_delimiter_row_is_aligned_by_role() {
        let table = gfm::tables("| Description | Qty | Amount |\n| Design | 2 | $10 |\n")
            .into_iter()
            .next()
            .expect("a pipe table with no delimiter row is still a table");
        assert!(!table.layout.had_delimiter);
        let bill = BillTable::from_table(table, &Words::default())
            .expect("reads")
            .expect("bill table");
        // Numbers align right and the rest left.
        assert_eq!(
            bill.table().grid.alignments,
            [
                Role::Description.default_alignment(),
                Role::Quantity.default_alignment(),
                Role::Amount.default_alignment()
            ]
        );
        assert_eq!(bill.cell(0, Role::Description), "Design");
    }

    // ---- Item rows ----

    #[test]
    fn items_are_qty_times_rate_or_as_written() {
        let evaluation = evaluate(
            &[
                "| Design | 2.5 | $120.00 | |",
                "| Hosting | | | $45.50 |",
                "| Licence | 1 | $1,200 | $1,200.00 |",
            ],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(kinds(&evaluation), [RowKind::Item; 3]);
        let amounts: Vec<(Option<Dec>, bool)> = evaluation
            .rows
            .iter()
            .map(|r| (r.amount, r.computed))
            .collect();
        assert_eq!(
            amounts,
            [
                (Some(Dec::new(30_000, 2)), true),
                (Some(Dec::new(4550, 2)), false),
                (Some(Dec::new(120_000, 2)), true),
            ]
        );
        assert_eq!(evaluation.total, Dec::new(154_550, 2));
        assert_eq!(evaluation.final_total, None);
        assert!(evaluation.warnings.is_empty());
    }

    #[test]
    fn a_spacer_row_has_no_amount_and_counts_for_nothing() {
        let evaluation = evaluate(
            &["| Design | 1 | $10 | |", "| | | | |", "| &nbsp; | | | |"],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(
            kinds(&evaluation),
            [RowKind::Item, RowKind::Spacer, RowKind::Spacer]
        );
        assert_eq!(evaluation.rows[1].amount, None);
        assert_eq!(evaluation.total, Dec::new(1000, 2));
    }

    #[test]
    fn the_item_code_is_read_from_its_column() {
        let markdown = "| Code | Description | Qty | Rate | Amount |\n|--|--|--|--|--|\n| ARCH | Architecture | 1 | $5 | |\n| | Misc | | | $1 |\n";
        let bill = found(markdown).expect("reads").expect("bill table");
        let evaluation = bill.evaluate(&Words::default(), &usd()).expect("evaluates");
        let codes: Vec<Option<ItemCode>> = evaluation.rows.iter().map(|r| r.item.clone()).collect();
        assert_eq!(codes, [Some(ItemCode("ARCH".into())), None]);
    }

    // ---- Totals, subtotals and adjustments ----

    #[test]
    fn subtotal_tax_discount_and_total_follow_the_worked_example() {
        let evaluation = evaluate(
            &[
                "| Design | 10 | $100 | |",
                "| Build | 5 | $200 | |",
                "| **Subtotal** | | | |",
                "| Discount | | -10% | |",
                "| Sales tax | | 8.25% | |",
                "| Rush fee | | | +$50 |",
                "| Credit | | | -$25.00 |",
                "| **Total due** | | | |",
            ],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(
            kinds(&evaluation),
            [
                RowKind::Item,
                RowKind::Item,
                RowKind::Total,
                RowKind::Adjustment(Percent::parse("-10%", '.').expect("%").expect("reads")),
                RowKind::Adjustment(Percent::parse("8.25%", '.').expect("%").expect("reads")),
                RowKind::FixedAdjustment,
                RowKind::FixedAdjustment,
                RowKind::Total,
            ]
        );
        let amounts: Vec<Option<Dec>> = evaluation.rows.iter().map(|r| r.amount).collect();
        // Both percentages apply to the subtotal ($2,000), skipping the
        // adjustment between: -$200.00 and $165.00.
        assert_eq!(
            amounts,
            [
                Some(Dec::new(100_000, 2)),
                Some(Dec::new(100_000, 2)),
                Some(Dec::new(200_000, 2)),
                Some(Dec::new(-20_000, 2)),
                Some(Dec::new(16_500, 2)),
                Some(Dec::new(50, 0)),
                Some(Dec::new(-2_500, 2)),
                Some(Dec::new(199_000, 2)),
            ]
        );
        assert_eq!(evaluation.rows[3].applies_to, Some(2));
        assert_eq!(evaluation.rows[4].applies_to, Some(2));
        assert_eq!(evaluation.final_total, Some(7));
        assert_eq!(evaluation.total, Dec::new(199_000, 2));
    }

    #[test]
    fn a_subtotal_is_not_counted_twice_and_the_last_total_is_due() {
        let evaluation = evaluate(
            &[
                "| Design | 1 | $100 | |",
                "| **Subtotal** | | | |",
                "| Build | 1 | $50 | |",
                "| **Total** | | | |",
            ],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(evaluation.rows[1].amount, Some(Dec::new(100, 0)));
        // The total is every non-total row above: $150, not $250.
        assert_eq!(evaluation.rows[3].amount, Some(Dec::new(150, 0)));
        assert_eq!(evaluation.total, Dec::new(150, 0));
    }

    #[test]
    fn a_total_label_in_the_quantity_or_rate_column_still_counts() {
        let evaluation = evaluate(&["| Design | 1 | $100 | |", "| | | **Total** | |"], &usd())
            .expect("evaluates");
        assert_eq!(evaluation.rows[1].kind, RowKind::Total);
        // A total word that isn't bold is an ordinary row.
        let evaluation = evaluate(&["| Design | 1 | $100 | |", "| Total | | | $5 |"], &usd())
            .expect("evaluates");
        assert_eq!(evaluation.rows[1].kind, RowKind::Item);
        assert_eq!(evaluation.total, Dec::new(105, 0));
    }

    #[test]
    fn a_percentage_adjustment_rounds_half_away_from_zero() {
        // 8.25% of $10.10 is $0.83325: $0.83; 5% of $0.10 is $0.005: $0.01;
        // -5% of it, -$0.01.
        let evaluation =
            evaluate(&["| A | 1 | $10.10 | |", "| Tax | | 8.25% | |"], &usd()).expect("evaluates");
        assert_eq!(evaluation.rows[1].amount, Some(Dec::new(83, 2)));
        for (pct, cents) in [("5%", 1), ("-5%", -1)] {
            let evaluation = evaluate(
                &["| A | 1 | $0.10 | |", &format!("| Adj | | {pct} | |")],
                &usd(),
            )
            .expect("evaluates");
            assert_eq!(evaluation.rows[1].amount, Some(Dec::new(cents, 2)), "{pct}");
        }
    }

    #[test]
    fn a_deposit_row_needs_no_rate_and_is_taken_off_the_total() {
        let evaluation = evaluate(
            &[
                "| Design | 10 | $100 | |",
                "| **Subtotal** | | | |",
                "| Less deposit (Invoice 104) | | | $250.00 |",
                "| **Balance due** | | | |",
            ],
            &usd(),
        )
        .expect("evaluates");
        assert_eq!(evaluation.rows[2].kind, RowKind::FixedAdjustment);
        assert_eq!(evaluation.rows[2].applies_to, Some(1));
        assert_eq!(evaluation.total, Dec::new(75_000, 2));
    }

    // ---- Decimal-comma books ----

    #[test]
    fn decimal_comma_books_compute_and_write_in_their_style() {
        let rows = [
            "| Beratung | 2,5 | 120,00 € | |",
            "| Rabatt | | -10% | |",
            "| Steuer | | 19,5% | |",
            "| **Total** | | | |",
        ];
        let evaluation = evaluate(&rows, &eur()).expect("evaluates");
        let amounts: Vec<Option<Dec>> = evaluation.rows.iter().map(|r| r.amount).collect();
        assert_eq!(
            amounts,
            [
                Some(Dec::new(30_000, 2)),
                Some(Dec::new(-3_000, 2)),
                Some(Dec::new(5_850, 2)),
                Some(Dec::new(32_850, 2)),
            ]
        );
        let recalc = table(&rows)
            .recompute(&Words::default(), &eur())
            .expect("recomputes");
        let after: Vec<&str> = recalc.changes.iter().map(|c| c.after.as_str()).collect();
        assert_eq!(after, ["300,00 €", "-30,00 €", "58,50 €", "**328,50 €**"]);
        assert_eq!(table(&rows).commodity().as_deref(), Some("€"));
    }

    // ---- Strict cell parsing ----

    #[test]
    fn cells_that_are_not_numbers_are_refused() {
        for (row, expect_percent) in [
            ("| A | two | $10 | |", false),
            ("| A | 1 | ten | |", false),
            ("| A | | | $ten |", false),
            ("| A | | 5 percent% | |", true),
        ] {
            let problem = row_problem(evaluate(&["| B | 1 | $1 | |", row], &usd()));
            let is_percent = matches!(problem, RowProblem::Number(NumberError::NotPercent(_)));
            assert_eq!(is_percent, expect_percent, "{row}: {problem:?}");
            assert!(
                matches!(problem, RowProblem::Number(_)),
                "{row}: {problem:?}"
            );
        }
        // A rate with no quantity must still be money.
        let problem = row_problem(evaluate(&["| A | | soon | $5 |"], &usd()));
        assert!(matches!(problem, RowProblem::Number(_)), "{problem:?}");
    }

    #[test]
    fn the_error_names_the_row_and_its_line() {
        let err = evaluate(&["| Design | 1 | $1 | |", "| Build | x | $1 | |"], &usd())
            .expect_err("unreadable quantity");
        match &err {
            TableError::Row { at, .. } => {
                assert_eq!(
                    (at.index, at.line, at.description.as_str()),
                    (1, 4, "Build")
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(
            err.to_string()
                .starts_with("row 2 \u{201c}Build\u{201d} (line 4): "),
            "{err}"
        );
    }

    // ---- Malformed and empty tables ----

    #[test]
    fn malformed_rows_say_what_is_wrong() {
        // More cells than the header.
        let err = found("| Description | Amount |\n|:--|--:|\n| A | $1 | extra |\n")
            .expect_err("too many cells");
        assert!(matches!(
            err,
            TableError::Row {
                problem: RowProblem::TooManyCells {
                    found: 3,
                    expected: 2
                },
                ..
            }
        ));
        // A blank extra cell is only trailing padding.
        assert!(
            found("| Description | Amount |\n|:--|--:|\n| A | $1 | |\n")
                .expect("reads")
                .is_some()
        );
        assert!(matches!(
            row_problem(evaluate(&["| A | 2 | 10% | |"], &usd())),
            RowProblem::PercentWithQuantity
        ));
        assert!(matches!(
            row_problem(evaluate(&["| Discount | | -10% | |"], &usd())),
            RowProblem::NothingToAdjust
        ));
        assert!(matches!(
            row_problem(evaluate(&["| A | 2 | | |"], &usd())),
            RowProblem::MissingAmount
        ));
        // A description alone is an item with nothing to bill.
        assert!(matches!(
            row_problem(evaluate(&["| A | | | |"], &usd())),
            RowProblem::MissingAmount
        ));
    }

    #[test]
    fn short_rows_read_their_missing_cells_as_blank() {
        let evaluation = evaluate(&["| Design | 1 | $5 |", "| Hosting |"], &usd());
        // A row with only a description has no amount to bill.
        assert!(matches!(
            evaluation,
            Err(TableError::Row {
                problem: RowProblem::MissingAmount,
                ..
            })
        ));
        let evaluation = evaluate(&["| Design | 1 | $5 |"], &usd()).expect("evaluates");
        assert_eq!(evaluation.total, Dec::new(500, 2));
    }

    #[test]
    fn an_empty_table_totals_zero_and_needs_no_rewrite() {
        let bill = found("| Description | Qty | Rate | Amount |\n|:--|--:|--:|--:|\n")
            .expect("reads")
            .expect("bill table");
        let evaluation = bill.evaluate(&Words::default(), &usd()).expect("evaluates");
        assert!(evaluation.rows.is_empty());
        assert_eq!(evaluation.total, Dec::zero());
        assert_eq!(evaluation.final_total, None);
        assert!(
            bill.check(&Words::default(), &usd())
                .expect("checks")
                .is_empty()
        );
        assert_eq!(bill.commodity(), None);
        // A total row alone is zero.
        let evaluation = evaluate(&["| **Total** | | | |"], &usd()).expect("evaluates");
        assert_eq!(evaluation.total, Dec::zero());
    }

    // ---- Rewriting ----

    #[test]
    fn recalc_markdown_rewrites_only_what_disagrees() {
        let markdown = "# Invoice\n\n| Description | Qty | Rate | Amount |\n|:--|--:|--:|--:|\n| Design | 2 | $100 | $150.00 |\n| **Total** | | | |\n\nThanks.\n";
        let rewritten = recalc_markdown(markdown, &Words::default(), &usd())
            .expect("recalcs")
            .expect("changes");
        assert!(rewritten.starts_with("# Invoice\n\n"), "{rewritten}");
        assert!(rewritten.ends_with("\n\nThanks.\n"), "{rewritten}");
        assert!(rewritten.contains("$200.00"), "{rewritten}");
        assert!(rewritten.contains("**$200.00**"), "{rewritten}");
        assert_eq!(
            recalc_markdown(&rewritten, &Words::default(), &usd()).expect("recalcs"),
            None,
            "already agrees"
        );
        assert_eq!(
            recalc_markdown("No table.\n", &Words::default(), &usd()).expect("recalcs"),
            None
        );
    }

    #[test]
    fn check_reports_each_disagreement_without_changing_anything() {
        let bill = table(&["| Design | 2 | $100 | $150.00 |", "| **Total** | | | |"]);
        let found = bill.check(&Words::default(), &usd()).expect("checks");
        let messages: Vec<String> = found.iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert!(messages[0].contains("says $150.00, but the arithmetic gives $200.00"));
        assert!(messages[1].contains("the amount is blank; it should be **$200.00**"));
        // A matching figure in another spelling is left as written.
        let bill = table(&["| Design | 2 | $4000 | $8,000 |"]);
        assert!(
            bill.check(&Words::default(), &usd())
                .expect("checks")
                .is_empty()
        );
    }

    #[test]
    fn cells_outside_the_table_are_refused() {
        let bill = table(&["| Design | 1 | $1 | |"]);
        assert!(matches!(
            bill.with_cell(1, 0, "x"),
            Err(TableError::NoSuchCell { row: 1, col: 0 })
        ));
        assert!(matches!(
            bill.with_cell(0, 4, "x"),
            Err(TableError::NoSuchCell { row: 0, col: 4 })
        ));
        let edited = bill.with_cell(0, 3, "a | b").expect("in the table");
        // Pipes are escaped, so the row keeps its cells.
        assert_eq!(edited.cell(0, Role::Amount), "a \\| b");
    }
}
