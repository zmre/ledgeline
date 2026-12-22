//! The account tree a balance report is built from, and the rows it shows,
//! following hledger's `MultiBalanceReport` step by step (checked against
//! hledger 2.0.99, 2026-12-19).
//!
//! - Every account with postings is a node, its parents added; a node
//!   holds, per column, its own amount, the amount including its
//!   subaccounts, and how many postings it has, plus the same before the
//!   report's start (only `-H` reads that).
//! - **Boring** accounts aren't shown. An account is boring on its own when
//!   it is deeper than the depth limit, or every column looks zero (its own
//!   amount; at the depth limit in a tree, its amount including
//!   subaccounts; see [`amounts::looks_zero`]), unless `-E` keeps it: in a tree a leaf, in a list an
//!   account with postings. In a tree an account is only boring when it
//!   also has fewer than two subaccounts with something to show (or is
//!   dropped by `--drop`), so a parent with one shown child folds into the
//!   child's line (`assets:bank` on one line). In a list it is boring
//!   whenever it is boring on its own.
//! - Rows follow the tree, siblings in declaration order (declared
//!   accounts first, in the order their `account` directives were read,
//!   then the rest by name), or by amount with `-S`.

use std::collections::{HashMap, HashSet};

use crate::model::AccountDeclaration;
use crate::report_options::{Accumulation, DepthSpec};
use crate::reports::mixed_amount::MixedAmount;

use super::super::CommandError;
use super::amounts::{self, Precisions};

/// An amount and its precisions after valuation (see [`Node::value_columns`]).
pub(super) type Valued = Result<(MixedAmount, Precisions), CommandError>;

/// One account's amounts in one column (hledger's `BalanceData`).
#[derive(Debug, Clone, Default)]
pub(super) struct Balances {
    /// Its own postings' amounts.
    pub excl: MixedAmount,
    /// Its own and its subaccounts'.
    pub incl: MixedAmount,
    /// The precisions [`Self::excl`] and [`Self::incl`] look zero at.
    pub excl_precisions: Precisions,
    pub incl_precisions: Precisions,
    /// How many postings of its own.
    pub postings: usize,
}

impl Balances {
    fn add(&mut self, other: &Self) -> Result<(), CommandError> {
        amounts::add(&mut self.excl, &other.excl)?;
        amounts::add(&mut self.incl, &other.incl)?;
        self.excl_precisions.merge(&other.excl_precisions);
        self.incl_precisions.merge(&other.incl_precisions);
        self.postings += other.postings;
        Ok(())
    }
}

/// An account and its subaccounts.
#[derive(Debug, Clone)]
pub(super) struct Node {
    /// The full name; `root` for the tree's root, which holds what a depth
    /// of 0 folds every account into.
    pub name: String,
    /// How many components the name has (0 for the root).
    level: usize,
    /// Before the report's first column.
    pub pre: Balances,
    /// One per column.
    pub cols: Vec<Balances>,
    pub children: Vec<Node>,
    pub boring: bool,
    /// Where its `account` directive came among the journal's.
    pub declared: Option<usize>,
}

/// How the report is laid out, for the boring marks and the rows.
pub(super) struct Shape<'a> {
    /// `-t`.
    pub tree: bool,
    /// `-E`.
    pub empty: bool,
    /// `--drop`.
    pub drop: usize,
    pub depth: &'a DepthSpec,
    /// A `balance:` term: accounts are kept by their balance, so one with
    /// postings only before the report (dormant) is kept, as `-E` keeps an
    /// empty one.
    pub dormant: bool,
}

/// One row of the report, before totals and averages.
#[derive(Debug, Clone)]
pub(super) struct Row {
    pub name: String,
    pub display: String,
    pub indent: usize,
    pub cells: Vec<MixedAmount>,
}

impl Node {
    /// The root of a report with `width` columns.
    pub(super) fn root(width: usize) -> Self {
        Self::new("root".to_string(), 0, width)
    }

    fn new(name: String, level: usize, width: usize) -> Self {
        Self {
            name,
            level,
            pre: Balances::default(),
            cols: vec![Balances::default(); width],
            children: Vec::new(),
            boring: false,
            declared: None,
        }
    }

    /// The node for account `name`, added (with its parents) if missing;
    /// `added` sees each node made on the way.
    fn path_mut(&mut self, name: &str, added: &mut dyn FnMut(&mut Node)) -> &mut Node {
        let width = self.cols.len();
        let mut node = self;
        let mut end = 0;
        for (k, component) in name.split(':').enumerate() {
            end += component.len() + usize::from(k > 0);
            let prefix = name.get(..end).unwrap_or(name);
            let at = match node.children.iter().position(|child| child.name == prefix) {
                Some(at) => at,
                None => {
                    let mut child = Node::new(prefix.to_string(), k + 1, width);
                    added(&mut child);
                    node.children.push(child);
                    node.children.len() - 1
                }
            };
            node = &mut node.children[at];
        }
        node
    }

    /// Where account `name`'s own postings go: `...` (what a depth of 0
    /// makes every account) is the root's own.
    pub(super) fn account_mut(&mut self, name: &str) -> &mut Node {
        if name == "..." {
            return self;
        }
        self.path_mut(name, &mut |_| {})
    }

    /// Each node's amounts including its subaccounts'.
    pub(super) fn sum_inclusive(&mut self) -> Result<(), CommandError> {
        for child in &mut self.children {
            child.sum_inclusive()?;
        }
        self.pre.incl = self.pre.excl.clone();
        self.pre.incl_precisions = self.pre.excl_precisions.clone();
        for child in &self.children {
            amounts::add(&mut self.pre.incl, &child.pre.incl)?;
            self.pre.incl_precisions.merge(&child.pre.incl_precisions);
        }
        for (k, col) in self.cols.iter_mut().enumerate() {
            col.incl = col.excl.clone();
            col.incl_precisions = col.excl_precisions.clone();
            for child in &self.children {
                amounts::add(&mut col.incl, &child.cols[k].incl)?;
                col.incl_precisions.merge(&child.cols[k].incl_precisions);
            }
        }
        Ok(())
    }

    /// Each column's changes made cumulative from the report's start
    /// (`--cumulative`), or from everything before it (`-H`). Posting
    /// counts accumulate too, as in hledger.
    pub(super) fn accumulate(&mut self, accumulation: Accumulation) -> Result<(), CommandError> {
        let mut running = match accumulation {
            Accumulation::Change => return Ok(()),
            Accumulation::Cumulative => Balances::default(),
            Accumulation::Historical => self.pre.clone(),
        };
        for col in &mut self.cols {
            running.add(col)?;
            col.clone_from(&running);
        }
        self.children
            .iter_mut()
            .try_for_each(|child| child.accumulate(accumulation))
    }

    /// Each column's amounts, with and without subaccounts, replaced by
    /// what `value` makes of them and their precisions in that column.
    pub(super) fn value_columns(
        &mut self,
        value: &dyn Fn(&MixedAmount, &Precisions, usize) -> Valued,
    ) -> Result<(), CommandError> {
        for (k, col) in self.cols.iter_mut().enumerate() {
            (col.excl, col.excl_precisions) = value(&col.excl, &col.excl_precisions, k)?;
            (col.incl, col.incl_precisions) = value(&col.incl, &col.incl_precisions, k)?;
        }
        self.children
            .iter_mut()
            .try_for_each(|child| child.value_columns(value))
    }

    /// The balance before the first column, with and without subaccounts,
    /// replaced by what `value` makes of it and its precisions.
    pub(super) fn value_pre(
        &mut self,
        value: &dyn Fn(&MixedAmount, &Precisions) -> Valued,
    ) -> Result<(), CommandError> {
        let pre = &mut self.pre;
        (pre.excl, pre.excl_precisions) = value(&pre.excl, &pre.excl_precisions)?;
        (pre.incl, pre.incl_precisions) = value(&pre.incl, &pre.incl_precisions)?;
        self.children
            .iter_mut()
            .try_for_each(|child| child.value_pre(value))
    }

    /// Each column's balance replaced by how much it changed since the
    /// column before, the first column's since the balance before the
    /// report (hledger's `periodChanges`). Posting counts stay, as in
    /// hledger, which subtracts amounts only.
    pub(super) fn period_changes(&mut self) -> Result<(), CommandError> {
        let mut before = self.pre.clone();
        for col in &mut self.cols {
            let balance = col.clone();
            amounts::add(&mut col.excl, &amounts::negate(&before.excl)?)?;
            amounts::add(&mut col.incl, &amounts::negate(&before.incl)?)?;
            col.excl_precisions.merge(&before.excl_precisions);
            col.incl_precisions.merge(&before.incl_precisions);
            before = balance;
        }
        self.children.iter_mut().try_for_each(Node::period_changes)
    }

    /// Every amount negated (`--invert`).
    pub(super) fn invert(&mut self) -> Result<(), CommandError> {
        for col in &mut self.cols {
            col.excl = amounts::negate(&col.excl)?;
            col.incl = amounts::negate(&col.incl)?;
        }
        self.children.iter_mut().try_for_each(Node::invert)
    }

    /// Mark the accounts that aren't shown (see the module docs). With a
    /// depth of 0, only the root (every account folded into `...`) is.
    pub(super) fn mark_boring(&mut self, shape: &Shape<'_>) {
        if shape.depth.flat == Some(0) && shape.depth.rules.is_empty() {
            self.set_boring_below();
            self.boring = false;
            return;
        }
        self.mark_boring_below(shape);
        self.boring = true;
    }

    fn set_boring_below(&mut self) {
        for child in &mut self.children {
            child.set_boring_below();
            child.boring = true;
        }
    }

    fn mark_boring_below(&mut self, shape: &Shape<'_>) {
        for child in &mut self.children {
            child.mark_boring_below(shape);
            child.boring = child.boring_alone(shape) && child.boring_parent(shape);
        }
    }

    fn boring_alone(&self, shape: &Shape<'_>) -> bool {
        let limit = shape.depth.depth_for(&self.name).unwrap_or(usize::MAX);
        let at_limit = shape.tree && self.level == limit;
        let zero = self.cols.iter().all(|col| {
            if at_limit {
                amounts::looks_zero(&col.incl, &col.incl_precisions)
            } else {
                amounts::looks_zero(&col.excl, &col.excl_precisions)
            }
        });
        let kept_empty = (shape.empty || shape.dormant)
            && if shape.tree {
                self.children.is_empty()
            } else {
                self.cols.iter().any(|col| col.postings > 0)
                    || (shape.dormant && self.pre.postings > 0)
            };
        self.level > limit || (zero && !kept_empty)
    }

    fn boring_parent(&self, shape: &Shape<'_>) -> bool {
        if !shape.tree {
            return true;
        }
        let interesting = self
            .children
            .iter()
            .filter(|child| child.shows_something())
            .count();
        interesting < 2 || self.level <= shape.drop
    }

    fn shows_something(&self) -> bool {
        !self.boring || self.children.iter().any(Node::shows_something)
    }

    fn all_boring(&self) -> bool {
        self.boring && self.children.iter().all(Node::all_boring)
    }

    /// Add `declared` accounts (`--declared -E`): each is shown, though it
    /// has no postings, and so is an account already in the tree that one
    /// names; the parents they bring keep the marks they had, or are
    /// boring when new.
    pub(super) fn add_declared(&mut self, declared: &[String]) {
        let names: HashSet<&str> = declared.iter().map(String::as_str).collect();
        for name in declared {
            let mut end = 0;
            for (k, component) in name.split(':').enumerate() {
                end += component.len() + usize::from(k > 0);
                let prefix = name.get(..end).unwrap_or(name);
                let is_declared = names.contains(prefix);
                let mut made = false;
                let node = self.path_mut(prefix, &mut |node| {
                    node.boring = !is_declared;
                    made = true;
                });
                if !made {
                    node.boring = node.boring && !is_declared;
                }
            }
        }
    }

    /// Note each node's place among `declarations`.
    pub(super) fn set_declarations(&mut self, declarations: &[AccountDeclaration]) {
        let order: HashMap<&str, usize> = declarations
            .iter()
            .enumerate()
            .rev()
            .map(|(k, declaration)| (declaration.name.0.as_str(), k))
            .collect();
        self.set_declarations_from(&order);
    }

    fn set_declarations_from(&mut self, order: &HashMap<&str, usize>) {
        self.declared = order.get(self.name.as_str()).copied();
        for child in &mut self.children {
            child.set_declarations_from(order);
        }
    }

    /// Siblings in declaration order, then by name (hledger's default).
    pub(super) fn sort_by_declaration(&mut self) {
        self.children.sort_by(|a, b| {
            (a.declared.unwrap_or(usize::MAX), &a.name)
                .cmp(&(b.declared.unwrap_or(usize::MAX), &b.name))
        });
        self.children.iter_mut().for_each(Node::sort_by_declaration);
    }

    /// Siblings by their amount including subaccounts, largest first, then
    /// by name (`-t -S`): the sum of the columns, or with `-H` or
    /// `--cumulative` the last column.
    pub(super) fn sort_by_amount(
        &mut self,
        accumulation: Accumulation,
    ) -> Result<(), CommandError> {
        let mut keyed = std::mem::take(&mut self.children)
            .into_iter()
            .map(|child| {
                let key = match accumulation {
                    Accumulation::Change => amounts::sum(child.cols.iter().map(|col| &col.incl))?,
                    _ => child
                        .cols
                        .last()
                        .map(|col| col.incl.clone())
                        .unwrap_or_default(),
                };
                Ok((key, child))
            })
            .collect::<Result<Vec<_>, CommandError>>()?;
        keyed.sort_by(|(a_key, a), (b_key, b)| {
            amounts::compare(b_key, a_key).then_with(|| a.name.cmp(&b.name))
        });
        self.children = keyed.into_iter().map(|(_, child)| child).collect();
        self.children
            .iter_mut()
            .try_for_each(|child| child.sort_by_amount(accumulation))
    }

    /// The rows the tree shows, in order (hledger's `buildReportRows`).
    pub(super) fn rows(&self, shape: &Shape<'_>) -> Vec<Row> {
        let mut rows = Vec::new();
        let start = -isize::try_from(shape.drop).unwrap_or(isize::MAX);
        self.collect_rows(shape, true, start, 0, &mut rows);
        rows
    }

    fn collect_rows(
        &self,
        shape: &Shape<'_>,
        is_root: bool,
        depth: isize,
        boring_parents: usize,
        rows: &mut Vec<Row>,
    ) {
        if self.all_boring() {
            return;
        }
        let (depth, boring_parents) = if self.boring && is_root {
            (depth, 0)
        } else if self.boring && depth < 0 {
            (depth + 1, 0)
        } else if self.boring {
            (depth, boring_parents + 1)
        } else {
            rows.push(self.row(shape, depth, boring_parents));
            (depth + 1, 0)
        };
        for child in &self.children {
            child.collect_rows(shape, false, depth, boring_parents, rows);
        }
    }

    fn row(&self, shape: &Shape<'_>, depth: isize, boring_parents: usize) -> Row {
        let cells = self
            .cols
            .iter()
            .map(|col| {
                if shape.tree {
                    col.incl.clone()
                } else {
                    col.excl.clone()
                }
            })
            .collect();
        if depth == 0 && self.name == "root" {
            return Row {
                name: "...".to_string(),
                display: "...".to_string(),
                indent: 0,
                cells,
            };
        }
        let dropped = drop_components(shape.drop, &self.name);
        let (display, indent) = if shape.tree {
            let components: Vec<&str> = dropped.split(':').collect();
            let keep = components.len().saturating_sub(boring_parents + 1);
            (
                components[keep..].join(":"),
                usize::try_from(depth).unwrap_or(0),
            )
        } else {
            (dropped, 0)
        };
        Row {
            name: self.name.clone(),
            display,
            indent,
            cells,
        }
    }
}

/// `name` without its first `n` components; `...` when none are left
/// (hledger's `accountNameDrop`).
fn drop_components(n: usize, name: &str) -> String {
    let rest: Vec<&str> = name.split(':').skip(n).collect();
    if rest.is_empty() {
        "...".to_string()
    } else {
        rest.join(":")
    }
}
