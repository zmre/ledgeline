//! hledger 2's amount expressions ("inline math"): `$50.20 + $16.54`,
//! `($92.00 + $15.00) / 3`, `3 * $4.99 - $2`.
//!
//! The rules, from the hledger 2.0 manual ("Amount expressions") and checked
//! against the binary on invented snippets (2026-12-04):
//!
//! - `+ - * /` and parentheses; `*` and `/` bind tighter; otherwise left to
//!   right. A minus sign may precede parentheses: `-($1 + $2)`.
//! - `+` and `-` need one commodity; a plain number takes the other side's
//!   (`$10 + 5` is `$15`). The result is exact, at the wider operand's places.
//! - `*` and `/` need a plain number on at least one side; the result is in the
//!   other side's commodity (`1 / 1.25 EUR` is `0.8 EUR`). With two plain
//!   numbers the result has the left one's places (`1 / 3.00` is 0).
//! - The result of a `*` or `/` is rounded half-to-even to the ENTRY's places
//!   for its commodity (the most places written in that commodity anywhere in
//!   the transaction, costs and the plain numbers excluded). That needs the
//!   whole transaction, so evaluation here is exact and the rounding is the
//!   caller's ([`Evaluated::rounds`]). Rounding happens once, at the end:
//!   `$1.00/3 + $1.00/3 + $1.00/3` is `$1.00`, not `$0.99`.
//! - A cost expression is never rounded; a non-terminating one shows at eight
//!   places (more if written), as hledger prints `@ $0.33333333`.
//! - hledger keeps only the result, and so does the model.
// A full re-render keeps an unchanged posting's line, expression and all
// (`edit::render_replacement`); only a posting the user changed is written as
// its value.

use super::{AmountCtx, ParseError, is_commodity_char, numeric_prefix_len, parse_amount};
use crate::decimal::{Dec, MAX_PARSE_PLACES};
use crate::model::{Amount, AmountStyle, Commodity, CommoditySide};

/// The display precision hledger gives a non-terminating cost.
const REPEATING_COST_PRECISION: u32 = 8;

/// An evaluated expression.
#[derive(Debug)]
pub(super) struct Evaluated {
    /// The value. For a `*`/`/` result its precision is provisional until the
    /// caller rounds it to the entry's places.
    pub amount: Amount,
    /// Whether a `*` or `/` was applied, so the caller must round.
    pub rounds: bool,
    /// Whether a division did not terminate within ten places.
    pub inexact: bool,
    /// Each amount literal's commodity and written places (plain numbers
    /// excluded) — what counts toward the entry's places.
    pub literals: Vec<(Commodity, u32)>,
}

/// One operand: a plain number (its value and written places) or an amount.
enum Value {
    Plain(Dec, u32),
    Amount(Amount),
}

/// Evaluate `text` as an amount expression.
///
/// # Errors
/// [`ParseError::MalformedAmount`] for anything that is not one — including a
/// lone amount, which the caller has already tried as such.
pub(super) fn evaluate(text: &str, amt: AmountCtx) -> Result<Evaluated, ParseError> {
    let mut parser = Parser {
        text,
        at: 0,
        amt,
        literals: Vec::new(),
        rounds: false,
        inexact: false,
        operators: 0,
        depth: 0,
    };
    let value = parser.expr()?;
    parser.skip_ws();
    if parser.at != text.len() || parser.operators == 0 {
        return Err(malformed(text));
    }
    let amount = match value {
        Value::Amount(amount) => amount,
        Value::Plain(quantity, places) => plain_amount(quantity, places, amt, &mut parser.literals),
    };
    Ok(Evaluated {
        amount,
        rounds: parser.rounds,
        inexact: parser.inexact,
        literals: parser.literals,
    })
}

/// Evaluate a cost (`@ EXPR`, `@@ EXPR`): exact, never rounded, shown at all
/// its places or at eight for a repeating decimal.
///
/// # Errors
/// As [`evaluate`].
pub(super) fn evaluate_cost(text: &str, amt: AmountCtx) -> Result<Amount, ParseError> {
    let evaluated = evaluate(text, amt)?;
    let written = evaluated
        .literals
        .iter()
        .filter(|(commodity, _)| *commodity == evaluated.amount.commodity)
        .map(|(_, places)| *places)
        .max()
        .unwrap_or(0);
    let mut amount = evaluated.amount;
    amount.style.precision = if evaluated.inexact {
        REPEATING_COST_PRECISION.max(written)
    } else {
        amount.quantity.places.max(written)
    };
    Ok(amount)
}

/// A plain-number result: in the `D` commodity when one is in force (whose
/// places then count), else a bare number.
fn plain_amount(
    quantity: Dec,
    places: u32,
    amt: AmountCtx,
    literals: &mut Vec<(Commodity, u32)>,
) -> Amount {
    match amt.default_commodity {
        Some((commodity, style)) => {
            literals.push((commodity.clone(), style.precision.max(places)));
            Amount {
                commodity_as_written: None,
                commodity: commodity.clone(),
                quantity,
                style: AmountStyle {
                    precision: style.precision.max(places),
                    ..style.clone()
                },
                cost: None,
                lot: None,
            }
        }
        None => {
            // A bare-number result counts toward the entry's places for bare
            // numbers: `100.00 / 3` is 33.33.
            literals.push((Commodity(String::new()), places));
            plain(quantity, places)
        }
    }
}

fn plain(quantity: Dec, places: u32) -> Amount {
    Amount {
        commodity_as_written: None,
        commodity: Commodity(String::new()),
        quantity,
        style: AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: places,
        },
        cost: None,
        lot: None,
    }
}

fn malformed(text: &str) -> ParseError {
    ParseError::MalformedAmount(text.trim().to_string())
}

struct Parser<'t, 'a> {
    text: &'t str,
    at: usize,
    amt: AmountCtx<'a>,
    literals: Vec<(Commodity, u32)>,
    rounds: bool,
    inexact: bool,
    /// How many operators were read; zero means this was no expression.
    operators: usize,
    /// How deep [`Parser::factor`] is nested (parentheses, signs before them).
    depth: usize,
}

/// The deepest an expression may nest: far past any real amount, and far
/// short of a stack overflow (which would abort the app, not fail the line).
/// A level takes about 10 KB of stack in a debug build, so 32 fits a 512 KB
/// mobile secondary thread with room to spare.
const MAX_DEPTH: usize = 32;

impl Parser<'_, '_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn skip_ws(&mut self) {
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start().len();
    }

    fn expr(&mut self) -> Result<Value, ParseError> {
        let mut left = self.term()?;
        loop {
            self.skip_ws();
            let op = match self.peek() {
                Some(op @ ('+' | '-')) => op,
                _ => return Ok(left),
            };
            self.at += 1;
            self.operators += 1;
            let right = self.term()?;
            left = self.add(left, right, op == '-')?;
        }
    }

    fn term(&mut self) -> Result<Value, ParseError> {
        let mut left = self.factor()?;
        loop {
            self.skip_ws();
            let op = match self.peek() {
                Some(op @ ('*' | '/')) => op,
                _ => return Ok(left),
            };
            self.at += 1;
            self.operators += 1;
            self.rounds = true;
            let right = self.factor()?;
            left = if op == '*' {
                self.mul(left, right)?
            } else {
                self.div(left, right)?
            };
        }
    }

    fn factor(&mut self) -> Result<Value, ParseError> {
        if self.depth >= MAX_DEPTH {
            return Err(malformed(self.text));
        }
        self.depth += 1;
        let value = self.nested();
        self.depth -= 1;
        value
    }

    /// [`Parser::factor`] below its depth check.
    fn nested(&mut self) -> Result<Value, ParseError> {
        self.skip_ws();
        match self.peek() {
            Some('(') => {
                self.at += 1;
                self.operators += 1;
                let value = self.expr()?;
                self.skip_ws();
                if self.peek() != Some(')') {
                    return Err(malformed(self.text));
                }
                self.at += 1;
                Ok(value)
            }
            Some(sign @ ('-' | '+')) if self.text[self.at + 1..].trim_start().starts_with('(') => {
                self.at += 1;
                let value = self.factor()?;
                if sign == '-' {
                    negate(value)
                } else {
                    Ok(value)
                }
            }
            Some(_) => self.literal(),
            None => Err(malformed(self.text)),
        }
    }

    /// One amount literal (`$4.99`, `10 EUR`, `-$5`, `3`, `"x y" 2`), read up
    /// to the next operator, and parsed as any posting amount is.
    fn literal(&mut self) -> Result<Value, ParseError> {
        let start = self.at;
        let end = literal_end(self.text, start).ok_or_else(|| malformed(self.text))?;
        let token = &self.text[start..end];
        self.at = end;
        let bare = AmountCtx {
            default_commodity: None,
            ..self.amt
        };
        let amount = parse_amount(token.trim(), bare)?;
        if amount.commodity.0.is_empty() {
            return Ok(Value::Plain(amount.quantity, amount.quantity.places));
        }
        self.literals
            .push((amount.commodity.clone(), amount.style.precision));
        Ok(Value::Amount(amount))
    }

    fn add(&self, left: Value, right: Value, subtract: bool) -> Result<Value, ParseError> {
        let right = if subtract { negate(right)? } else { right };
        Ok(match (left, right) {
            (Value::Plain(a, p), Value::Plain(b, q)) => Value::Plain(a.add(b)?, p.max(q)),
            (Value::Amount(amount), Value::Plain(n, p))
            | (Value::Plain(n, p), Value::Amount(amount)) => {
                let quantity = amount.quantity.add(n)?;
                Value::Amount(restyled(amount, quantity, p))
            }
            (Value::Amount(a), Value::Amount(b)) => {
                if a.commodity != b.commodity {
                    return Err(ParseError::MalformedAmount(format!(
                        "{}: + and - need amounts in the same commodity ({} and {})",
                        self.text.trim(),
                        a.commodity.0,
                        b.commodity.0
                    )));
                }
                let quantity = a.quantity.add(b.quantity)?;
                let places = b.style.precision;
                Value::Amount(restyled(a, quantity, places))
            }
        })
    }

    fn mul(&self, left: Value, right: Value) -> Result<Value, ParseError> {
        Ok(match (left, right) {
            // Two plain numbers keep the left one's places, as hledger does:
            // `1.0 * 3.333` is 3.3.
            (Value::Plain(a, p), Value::Plain(b, _)) => Value::Plain(a.mul(b)?, p),
            (Value::Amount(amount), Value::Plain(n, _))
            | (Value::Plain(n, _), Value::Amount(amount)) => {
                let quantity = amount.quantity.mul(n)?;
                Value::Amount(restyled(amount, quantity, 0))
            }
            (Value::Amount(_), Value::Amount(_)) => return Err(self.needs_plain("*")),
        })
    }

    fn div(&mut self, left: Value, right: Value) -> Result<Value, ParseError> {
        let mut quotient = |a: Dec, b: Dec| -> Result<Dec, ParseError> {
            let (value, exact) = a.div(b, MAX_PARSE_PLACES).map_err(|e| match e {
                crate::decimal::DecError::DivideByZero => {
                    ParseError::MalformedAmount(format!("{}: division by zero", self.text.trim()))
                }
                other => ParseError::Decimal(other),
            })?;
            self.inexact |= !exact;
            Ok(value)
        };
        Ok(match (left, right) {
            (Value::Plain(a, p), Value::Plain(b, _)) => Value::Plain(quotient(a, b)?, p),
            (Value::Amount(amount), Value::Plain(n, _)) => {
                let quantity = quotient(amount.quantity, n)?;
                Value::Amount(restyled(amount, quantity, 0))
            }
            (Value::Plain(n, _), Value::Amount(amount)) => {
                let quantity = quotient(n, amount.quantity)?;
                Value::Amount(restyled(amount, quantity, 0))
            }
            (Value::Amount(_), Value::Amount(_)) => return Err(self.needs_plain("/")),
        })
    }

    fn needs_plain(&self, op: &str) -> ParseError {
        ParseError::MalformedAmount(format!(
            "{}: {op} needs a plain number on at least one side",
            self.text.trim()
        ))
    }
}

/// `amount` with a new quantity, its precision widened to `places`.
fn restyled(amount: Amount, quantity: Dec, places: u32) -> Amount {
    let precision = amount.style.precision.max(places);
    Amount {
        quantity,
        style: AmountStyle {
            precision,
            ..amount.style
        },
        ..amount
    }
}

fn negate(value: Value) -> Result<Value, ParseError> {
    Ok(match value {
        Value::Plain(n, p) => Value::Plain(n.neg()?, p),
        Value::Amount(amount) => {
            let quantity = amount.quantity.neg()?;
            Value::Amount(Amount { quantity, ..amount })
        }
    })
}

/// Where the amount literal starting at `start` ends: an optional sign, a
/// left-side commodity (quoted or bare) or a number with an optional
/// right-side commodity. Operators, parentheses and the whitespace before them
/// end it; a bare commodity never begins with an operator, so `3 * $4.99`
/// reads `3`, not the commodity `*`.
fn literal_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = start;
    let skip_ws = |at: &mut usize| {
        while *at < bytes.len() && (bytes[*at] == b' ' || bytes[*at] == b'\t') {
            *at += 1;
        }
    };
    if matches!(bytes.get(at), Some(b'-' | b'+')) {
        at += 1;
        skip_ws(&mut at);
    }
    let left = commodity_len(&text[at..]);
    if left > 0 {
        at += left;
        skip_ws(&mut at);
        if matches!(bytes.get(at), Some(b'-' | b'+')) {
            at += 1;
            skip_ws(&mut at);
        }
        let number = numeric_prefix_len(&text[at..]);
        return (number > 0).then_some(at + number);
    }
    let number = numeric_prefix_len(&text[at..]);
    if number == 0 {
        return None;
    }
    at += number;
    let after_number = at;
    skip_ws(&mut at);
    let right = commodity_len(&text[at..]);
    Some(if right > 0 { at + right } else { after_number })
}

/// The byte length of a commodity symbol at the start of `text`: a quoted one,
/// or a run of commodity characters that does not begin with an operator.
fn commodity_len(text: &str) -> usize {
    if let Some(quoted) = text.strip_prefix('"') {
        return quoted.find('"').map_or(0, |end| end + 2);
    }
    if text.starts_with(['*', '/']) {
        return 0;
    }
    text.char_indices()
        .find(|(_, c)| !is_commodity_char(*c) || matches!(c, '*' | '/'))
        .map_or(text.len(), |(at, _)| at)
}
