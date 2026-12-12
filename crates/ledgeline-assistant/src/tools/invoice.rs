//! `check_invoice`: check an extraction before proposing from
//! it. Rust does the arithmetic exactly — the lines sum to the subtotal, and
//! subtotal plus tax, fees and tip is the total — and every number must
//! appear in an attachment of this conversation, so an invented or misread
//! line is caught. It can't catch two prices swapped between items;
//! keeping rows intact at extraction is what guards against that.

use async_trait::async_trait;
use ledgeline_core::Dec;
use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::{Tool, ToolContext, ToolError, ToolOutput, args};
use crate::config::Tier;
use crate::datasets::plain;

pub(crate) struct CheckInvoice;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    description: String,
    amount: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InvoiceArgs {
    lines: Vec<Line>,
    #[serde(default)]
    subtotal: Option<String>,
    #[serde(default)]
    tax: Option<String>,
    #[serde(default)]
    fees: Option<String>,
    #[serde(default)]
    tip: Option<String>,
    total: String,
}

/// A plain decimal, strictly: an optional `-`, digits, at most one `.`.
/// Currency signs, commas and stray characters are refused, never stripped.
fn number(what: &str, text: &str) -> Result<Dec, String> {
    let text = text.trim();
    let ok = !text.is_empty()
        && text
            .trim_start_matches('-')
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
        && text.matches('.').count() <= 1
        && text
            .trim_start_matches('-')
            .starts_with(|c: char| c.is_ascii_digit());
    if !ok {
        return Err(format!(
            "{what} \"{text}\" is not a plain decimal like 14.99"
        ));
    }
    Dec::parse(text, '.').map_err(|_| format!("{what} \"{text}\" is not a number"))
}

fn same(a: Dec, b: Dec) -> bool {
    a.sub(b).is_ok_and(|d| d.mantissa == 0)
}

/// Whether `value` is written in `text` (as `14.99`, `$14.99`, `1,234.50`,
/// `14,99 €`, `1.234,50`…).
///
/// Each number in the text is read both ways, `.` as the decimal mark and
/// `,` as the decimal mark, strictly ([`Dec::parse_strict`]): the other
/// separator may only group thousands in threes. Stripping every comma, as
/// this once did, turned a receipt's `12,99 €` into 1299, so a model that
/// misread 12.99 as 1299 passed the check.
fn appears(text: &str, value: Dec) -> bool {
    let value = value.abs().unwrap_or(value);
    crate::proposal::number_literals(text)
        .into_iter()
        .flat_map(|literal| {
            // `Qty 2 14.99` joins into one literal over the space; its parts
            // are numbers too.
            std::iter::once(literal).chain(literal.split([' ', '\u{a0}']))
        })
        .any(|literal| {
            ['.', ',']
                .iter()
                .any(|mark| Dec::parse_strict(literal, *mark).is_ok_and(|read| read == value))
        })
}

#[async_trait]
impl Tool for CheckInvoice {
    fn name(&self) -> &'static str {
        "check_invoice"
    }
    fn tier(&self) -> Tier {
        Tier::Help
    }
    fn description(&self) -> &'static str {
        "Check an invoice or receipt you read from an attachment BEFORE proposing anything from \
         it: give every line item with its amount, and the subtotal, tax, fees, tip and total as \
         plain decimals (14.99, no currency sign). {app} checks the arithmetic and that each \
         number appears in the attachment."
    }
    fn schema(&self) -> Json {
        json!({
            "type": "object",
            "properties": {
                "lines": {"type": "array", "minItems": 1, "items": {"type": "object", "properties": {
                    "description": {"type": "string"}, "amount": {"type": "string"}}, "required": ["description", "amount"]}},
                "subtotal": {"type": "string"},
                "tax": {"type": "string"},
                "fees": {"type": "string"},
                "tip": {"type": "string"},
                "total": {"type": "string"}
            },
            "required": ["lines", "total"]
        })
    }
    async fn call(&self, ctx: &ToolContext, arguments: Json) -> Result<ToolOutput, ToolError> {
        let input: InvoiceArgs = args(arguments)?;
        if input.lines.len() > 200 {
            return Err(ToolError("at most 200 lines".to_string()));
        }
        let lines = input
            .lines
            .iter()
            .map(|line| {
                number(
                    &format!("the amount of \"{}\"", line.description),
                    &line.amount,
                )
                .map(|n| (line, n))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(ToolError)?;
        let optional = |what: &str, value: &Option<String>| {
            value.as_deref().map(|v| number(what, v)).transpose()
        };
        let subtotal = optional("subtotal", &input.subtotal).map_err(ToolError)?;
        let extras = [
            optional("tax", &input.tax).map_err(ToolError)?,
            optional("fees", &input.fees).map_err(ToolError)?,
            optional("tip", &input.tip).map_err(ToolError)?,
        ];
        let total = number("total", &input.total).map_err(ToolError)?;
        let sum = lines
            .iter()
            .try_fold(Dec::new(0, 0), |sum, (_, n)| sum.add(*n))
            .map_err(|_| ToolError("the amounts overflowed".to_string()))?;
        let mut problems = Vec::new();
        let base = match subtotal {
            Some(subtotal) => {
                if !same(sum, subtotal) {
                    problems.push(format!(
                        "the lines sum to {}, not the subtotal {}",
                        plain(sum),
                        plain(subtotal)
                    ));
                }
                subtotal
            }
            None => sum,
        };
        let expected = extras
            .iter()
            .flatten()
            .try_fold(base, |sum, n| sum.add(*n))
            .map_err(|_| ToolError("the amounts overflowed".to_string()))?;
        if !same(expected, total) {
            problems.push(format!(
                "{} plus tax, fees and tip is {}, not the total {}",
                if subtotal.is_some() {
                    "the subtotal"
                } else {
                    "the lines"
                },
                plain(expected),
                plain(total)
            ));
        }
        let sources: Vec<String> = ctx
            .session
            .attachments()
            .into_iter()
            .map(|a| a.text)
            .collect();
        if sources.iter().all(String::is_empty) {
            problems.push(
                "there is no text attachment in this conversation to check the numbers against"
                    .to_string(),
            );
        } else {
            let mut all: Vec<(String, Dec)> = lines
                .iter()
                .map(|(line, n)| (line.description.clone(), *n))
                .collect();
            all.extend(subtotal.map(|n| ("subtotal".to_string(), n)));
            all.extend(
                extras
                    .iter()
                    .zip(["tax", "fees", "tip"])
                    .filter_map(|(n, what)| n.map(|n| (what.to_string(), n))),
            );
            all.push(("total".to_string(), total));
            for (what, n) in all {
                if !sources.iter().any(|text| appears(text, n)) {
                    problems.push(format!(
                        "{} for {what} doesn't appear in the attachment",
                        plain(n)
                    ));
                }
            }
        }
        if problems.is_empty() {
            Ok(ToolOutput {
                content:
                    "OK: the lines add up and every number appears in the attachment. Keep each \
                          price with its own item when you propose."
                        .to_string(),
                summary: format!(
                    "invoice checked: {} lines, total {}",
                    lines.len(),
                    plain(total)
                ),
            })
        } else {
            Err(ToolError(format!(
                "The extraction doesn't check out:\n- {}\nRead the attachment again and fix it before proposing.",
                problems.join("\n- ")
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_strict() {
        assert_eq!(number("x", "14.99"), Ok(Dec::new(1499, 2)));
        assert_eq!(number("x", "-5"), Ok(Dec::new(-5, 0)));
        for bad in [
            "$2.99", ">2.99", "，14.99", "1,234.00", "2.9.9", "", "abc", ".5",
        ] {
            assert!(number("x", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn appearing_numbers_match_whole_amounts() {
        let text = "iCloud+ $2.99\nThings 3 $9.99\nTotal $1,230.21";
        assert!(appears(text, Dec::new(299, 2)));
        assert!(appears(text, Dec::new(123_021, 2)), "grouping is ignored");
        assert!(!appears(text, Dec::new(99, 2)), "0.99 is not inside 9.99");
        assert!(!appears(text, Dec::new(30_21, 2)));
    }

    #[test]
    fn decimal_comma_attachments_match_their_value_not_a_hundredfold_one() {
        let text = "Kaffee 12,99 €\nKuchen 2 3,50 €\nSumme 1.234,56 €";
        assert!(appears(text, Dec::new(1299, 2)));
        assert!(!appears(text, Dec::new(1299, 0)), "12,99 is not 1299");
        assert!(appears(text, Dec::new(350, 2)));
        assert!(appears(text, Dec::new(123_456, 2)));
        assert!(!appears(text, Dec::new(123_456, 0)));
    }
}
