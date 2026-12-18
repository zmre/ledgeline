//! Lot annotations on posting amounts, read the way hledger 2.0 reads them.
//!
//! hledger 2 writes a lot's cost basis Beancount-style, as comma-separated
//! parts in braces after the amount, every part optional but in this order:
//!
//! ```text
//! 10 AAPL {2026-01-15, "L1", $50}      date, label, per-unit cost
//! 10 AAPL {$50}   10 AAPL {}           cost only; empty selector
//! ```
//!
//! It also reads Ledger's spellings, in any order after the amount:
//! `{$50}` / `{{$500}}` (total) / `{=$50}` (fixed price), `[2026-01-15]` and
//! `(L1)`. All of these were verified against the hledger 2.0 binary
//! (2026-12-04), including what they mean when nothing else is written: a
//! date- or label-only annotation is a lot with its cost left to inference.
//!
//! A lot is not a cost. [`Lot`] is kept apart from [`crate::model::Cost`], so
//! `10 AAPL {$50}` stays a lot acquisition and never turns into `@@ $500` (a
//! plain conversion under hledger 2).

use super::{
    AmountCtx, ParseError, analyze_number, is_iso_date, normalize_date, parse_amount,
    split_commodity_number,
};
use crate::decimal::{Dec, MAX_PARSE_PLACES};
use crate::model::{Amount, AmountStyle, CostKind, Lot, LotCost, LotNotation};

/// The precision hledger 2 shows a non-terminating cost basis at
/// (`3 AAPL {{$100}}` is `{$33.33333333}`), unless the total was written with
/// more places.
const REPEATING_BASIS_PRECISION: u32 = 8;

/// The lot annotation groups found in an amount's text, still unparsed.
#[derive(Default)]
pub(super) struct LotText {
    /// `{…}` or `{{…}}`: the inner text and whether it was doubled.
    braces: Option<(String, bool)>,
    /// Ledger's `[DATE]`.
    date: Option<String>,
    /// Ledger's `(NOTE)`.
    note: Option<String>,
}

impl LotText {
    /// A lone `{INNER}` group, as a lot subaccount's final part carries one;
    /// `None` when `inner` would not fit in one.
    pub(super) fn braces(inner: &str) -> Option<Self> {
        (!inner.contains(['{', '}'])).then(|| Self {
            braces: Some((inner.trim().to_string(), false)),
            ..Self::default()
        })
    }

    /// Whether any annotation was written.
    pub(super) fn is_empty(&self) -> bool {
        self.braces.is_none() && self.date.is_none() && self.note.is_none()
    }
}

/// Remove every lot annotation group from `text`, returning what is left (the
/// amount, any `@`/`@@` cost and any expression) and the groups.
///
/// Brace groups and `[DATE]` groups may sit anywhere outside quotes —
/// `10 AAPL {$50} @ $70` and `10 AAPL @ $70 {$50}` are both hledger 2 input.
/// A `[…]` group that is not all date characters stays where it is: hledger
/// reads `10 AA[PL` as the commodity `AA[PL`. A Ledger `(NOTE)` is taken only
/// where it follows a complete amount, so the parentheses of an amount
/// expression (`($92 + $15) / 3`, `-($1 + $2)`) are never mistaken for one.
///
/// # Errors
/// [`ParseError::MalformedAmount`] for an unterminated or stray brace, or two
/// groups of the same kind.
pub(super) fn split_lot_text(text: &str) -> Result<(String, LotText), ParseError> {
    let malformed = || ParseError::MalformedAmount(text.trim().to_string());
    let mut lot = LotText::default();
    let mut rest = String::with_capacity(text.len());
    let mut in_quote = false;
    let mut at = 0;
    while at < text.len() {
        let tail = &text[at..];
        let Some(ch) = tail.chars().next() else { break };
        if ch == '"' {
            in_quote = !in_quote;
        }
        if in_quote {
            rest.push(ch);
            at += ch.len_utf8();
            continue;
        }
        match ch {
            '{' => {
                let total = tail.starts_with("{{");
                let (open, close) = if total { ("{{", "}}") } else { ("{", "}") };
                let inner_start = open.len();
                let inner_len = closing(&tail[inner_start..], close).ok_or_else(malformed)?;
                if lot.braces.is_some() {
                    return Err(malformed());
                }
                let inner = &tail[inner_start..inner_start + inner_len];
                lot.braces = Some((inner.trim().to_string(), total));
                // Keep a space where the group was, so `10 AAPL{$5}@ $7` still
                // separates the amount from the cost.
                rest.push(' ');
                at += inner_start + inner_len + close.len();
            }
            '}' => return Err(malformed()),
            '[' => match tail[1..].find(']') {
                Some(end) if is_date_group(&tail[1..1 + end]) => {
                    if lot.date.is_some() {
                        return Err(malformed());
                    }
                    lot.date = Some(tail[1..1 + end].to_string());
                    rest.push(' ');
                    at += end + 2;
                }
                _ => {
                    rest.push(ch);
                    at += 1;
                }
            },
            _ => {
                rest.push(ch);
                at += ch.len_utf8();
            }
        }
    }
    if in_quote {
        // An unclosed quote is the amount parser's to report.
        return Ok((text.to_string(), LotText::default()));
    }
    let (rest, note) = trailing_note(&rest);
    if let Some(note) = note {
        lot.note = Some(note);
    }
    Ok((rest, lot))
}

/// The byte length of the text before the first `close` in `text` that is
/// outside double quotes (a label may contain a brace).
fn closing(text: &str, close: &str) -> Option<usize> {
    let mut in_quote = false;
    for (at, ch) in text.char_indices() {
        if ch == '"' {
            in_quote = !in_quote;
        } else if !in_quote && text[at..].starts_with(close) {
            return Some(at);
        }
    }
    None
}

/// Whether a `[…]` group's content is a Ledger lot date (all date
/// characters), as opposed to part of a commodity symbol.
fn is_date_group(inner: &str) -> bool {
    !inner.is_empty()
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | '.'))
}

/// Split a Ledger `(NOTE)` off the end of `text`, when it follows a complete
/// amount (the text before it is not empty and does not end in an operator or
/// an opening parenthesis).
///
/// Only the amount side of an `@` is looked at, so `10 AAPL (n) @ $70` works
/// as well as `10 AAPL @ $70`.
fn trailing_note(text: &str) -> (String, Option<String>) {
    let (amount_side, cost_side) = match top_level_at(text) {
        Some(at) => (&text[..at], &text[at..]),
        None => (text, ""),
    };
    // After the cost, as Ledger also allows: `10 AAPL @ $100 (lot A)`.
    if let Some((cost, note)) = note_at_end(cost_side) {
        return (format!("{amount_side}{cost}"), Some(note));
    }
    let trimmed = amount_side.trim_end();
    if !trimmed.ends_with(')') {
        return (text.to_string(), None);
    }
    let Some(open) = matching_open(trimmed) else {
        return (text.to_string(), None);
    };
    let before = trimmed[..open].trim_end();
    let follows_amount = !before.is_empty() && !before.ends_with(['+', '-', '*', '/', '(', '@']);
    if !follows_amount {
        return (text.to_string(), None);
    }
    let inner = trimmed[open + 1..trimmed.len() - 1].trim();
    let label = inner
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(inner);
    (format!("{before} {cost_side}"), Some(label.to_string()))
}

/// A `(NOTE)` ending a cost (`@ $100 (lot A)`): the cost without it, and the
/// note. Not a parenthesised cost expression (`@ ($1 + $2)`).
fn note_at_end(cost_side: &str) -> Option<(String, String)> {
    let trimmed = cost_side.trim_end();
    if !trimmed.ends_with(')') {
        return None;
    }
    let open = matching_open(trimmed)?;
    let before = trimmed[..open].trim_end();
    let amount = before.trim_start_matches('@').trim();
    if amount.is_empty() || before.ends_with(['+', '-', '*', '/', '(', '@']) {
        return None;
    }
    let inner = trimmed[open + 1..trimmed.len() - 1].trim();
    let label = inner
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(inner);
    Some((before.to_string(), label.to_string()))
}

/// The byte offset of the `(` matching the `)` that ends `text`.
fn matching_open(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, ch) in text.char_indices().rev() {
        match ch {
            ')' => depth += 1,
            '(' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The byte offset of the first `@` outside quotes and parentheses: where a
/// transacted cost begins.
pub(super) fn top_level_at(text: &str) -> Option<usize> {
    let mut in_quote = false;
    let mut depth = 0usize;
    for (at, ch) in text.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '(' if !in_quote => depth += 1,
            ')' if !in_quote => depth = depth.saturating_sub(1),
            '@' if !in_quote && depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// hledger's error for Ledger's fixated costs (`{=X}`, `{{=X}}`, `@ =X`).
const FIXATED_COST: &str = "fixated costs ({=AMT}, @ =AMT) are not supported; use an \
     ordinary cost (@ AMT) or cost basis ({AMT}), or for a fixed value, a separate commodity \
     with a single P price\n(hledger 2 refuses this)";

/// Turn the annotation groups into a [`Lot`] for an amount of `quantity`.
///
/// The context's default year resolves a yearless Ledger `[DATE]`; hledger's
/// own `{DATE, …}` must be a full ISO date.
///
/// # Errors
/// [`ParseError::MalformedAmount`] for parts out of order, a date written
/// twice, or a cost that is not an amount; [`ParseError::MalformedDate`] for a
/// bad date.
pub(super) fn build_lot(text: LotText, quantity: Dec, amt: AmountCtx) -> Result<Lot, ParseError> {
    let notation = if text.date.is_some() || text.note.is_some() {
        LotNotation::Ledger
    } else {
        LotNotation::Hledger
    };
    let mut date = None;
    let mut label = None;
    let mut cost = None;
    if let Some((inner, total)) = &text.braces {
        let (fixed, inner) = match inner.strip_prefix('=') {
            Some(rest) => (true, rest.trim()),
            None => (false, inner.as_str()),
        };
        // Ledger's fixated lot cost: read (the writers keep it), but hledger
        // rejects it since #2854, as it rejects `@ =X`.
        if fixed {
            amt.note(FIXATED_COST.to_string());
        }
        // hledger 2 reads a date and label in `{{DATE, "LABEL", TOTAL}}` too.
        let cost_text = if fixed {
            inner
        } else {
            let (parsed_date, parsed_label, rest) = basis_parts(inner)?;
            date = parsed_date;
            label = parsed_label;
            rest
        };
        if !cost_text.is_empty() {
            let kind = if *total {
                CostKind::Total
            } else {
                CostKind::Unit
            };
            cost = Some(lot_cost(cost_text, kind, fixed, quantity, amt)?);
        }
    }
    if let Some(written) = &text.date {
        if date.is_some() {
            return Err(ParseError::MalformedAmount(written.clone()));
        }
        date = Some(normalize_date(written, amt.default_year)?);
    }
    if let Some(note) = text.note {
        if label.is_some() {
            return Err(ParseError::MalformedAmount(note));
        }
        label = Some(note);
    }
    Ok(Lot {
        date,
        label,
        cost,
        notation,
    })
}

/// hledger's `{DATE, "LABEL", COST}`: the date (ISO only), the label (without
/// its quotes), and whatever is left for the cost. A part out of order leaves
/// text that is not an amount, which the caller then rejects — exactly where
/// hledger says "cost basis parts must be in this order".
fn basis_parts(inner: &str) -> Result<(Option<String>, Option<String>, &str), ParseError> {
    let mut rest = inner.trim();
    let date = match rest.split_once(',') {
        Some((head, tail)) if is_iso_date(head.trim()) => {
            rest = tail.trim();
            Some(head.trim().to_string())
        }
        _ if is_iso_date(rest) => {
            let date = rest.to_string();
            rest = "";
            Some(date)
        }
        _ => None,
    };
    let label = match rest.strip_prefix('"') {
        Some(after) => {
            let end = after
                .find('"')
                .ok_or_else(|| ParseError::MalformedAmount(inner.to_string()))?;
            let tail = after[end + 1..].trim_start();
            // A quoted string followed by a number is the cost's commodity
            // symbol (`{2026-01-01, "an, odd, commodity" 1,5}`), not a label.
            let symbol = tail
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
            if symbol {
                None
            } else {
                rest = tail.strip_prefix(',').unwrap_or(tail).trim();
                Some(after[..end].to_string())
            }
        }
        None => None,
    };
    Ok((date, label, rest))
}

/// Parse a lot's cost text and derive its per-unit basis.
fn lot_cost(
    text: &str,
    kind: CostKind,
    fixed: bool,
    quantity: Dec,
    amt: AmountCtx,
) -> Result<LotCost, ParseError> {
    let amount = parse_amount(text, amt)?;
    let (basis_quantity, precision) = match kind {
        CostKind::Unit => (amount.quantity, amount.style.precision),
        CostKind::Total => {
            let (unit, exact) = amount
                .quantity
                .abs()?
                .div(quantity.abs()?, MAX_PARSE_PLACES)?;
            let precision = if exact {
                unit.places
            } else {
                REPEATING_BASIS_PRECISION.max(amount.quantity.places)
            };
            (unit, precision)
        }
    };
    let basis = Amount {
        quantity: basis_quantity,
        style: AmountStyle {
            precision,
            ..amount.style.clone()
        },
        ..amount.clone()
    };
    let basis_literal_style = literal_style(text, amt, precision)?;
    Ok(LotCost {
        kind,
        fixed,
        amount,
        basis,
        basis_literal_style,
    })
}

/// The style of an amount literal as written — hledger 2 reports this, not the
/// commodity's canonical style, on `acostbasis.cbCost`: a decimal mark only if
/// the literal has one, its own digit groups, and `precision`.
fn literal_style(text: &str, amt: AmountCtx, precision: u32) -> Result<AmountStyle, ParseError> {
    let (_symbol, number, side, spaced) = split_commodity_number(text)?;
    let (mark, groups, _) = analyze_number(&number, amt.default_mark);
    Ok(AmountStyle {
        side,
        spaced,
        decimal_mark: mark.filter(|mark| number.contains(*mark)),
        digit_groups: groups,
        precision,
    })
}

/// Why `inner` (a lot subaccount's text inside its braces) is not a complete
/// lot name, in hledger 2's words (`parseLotName`).
pub(super) fn subaccount_problem(inner: &str) -> String {
    let text = format!("{{{inner}}}");
    let looks_dated = |part: &str| {
        part.len() >= 10
            && part.is_char_boundary(10)
            && part[..10].chars().all(|c| c.is_ascii_digit() || c == '-')
    };
    let mut rest = inner.trim();
    let mut date = None;
    if looks_dated(rest) {
        let (candidate, after) = rest.split_at(10);
        let after = after.trim_start();
        if after.is_empty() || after.starts_with(',') {
            if !is_iso_date(candidate) || crate::parse::normalize_date(candidate, None).is_err() {
                return format!("invalid date in lot name: {candidate}");
            }
            date = Some(candidate);
            rest = after.strip_prefix(',').unwrap_or(after).trim_start();
        } else {
            return format!(
                "Missing comma in lot name: {rest}\nDid you mean:              {candidate}, {after} ?"
            );
        }
    }
    let mut label = None;
    if let Some(after) = rest.strip_prefix('"')
        && let Some(end) = after.find('"')
    {
        let tail = after[end + 1..].trim_start();
        let costlike = tail
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
        if !costlike {
            label = Some(&after[..end]);
            rest = tail.strip_prefix(',').unwrap_or(tail).trim_start();
        }
    }
    let cost = rest.trim();
    if !cost.is_empty() {
        let out_of_order = looks_dated(cost)
            || cost.match_indices(',').any(|(at, _)| {
                let next = cost[at + 1..].trim_start();
                next.starts_with('"') || looks_dated(next)
            });
        if out_of_order {
            return format!(
                "lot name parts must be in this order (if present): {{DATE, \"LABEL\", COST}}: {text}"
            );
        }
        if !cost.chars().any(|c| c.is_ascii_digit()) {
            return format!("invalid lot name: {cost}");
        }
    }
    let _ = label;
    if date.is_none() || cost.is_empty() {
        return format!("lot subaccount name must contain a date and cost: {text}");
    }
    format!("invalid lot name: {cost}")
}
