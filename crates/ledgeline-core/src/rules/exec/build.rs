//! Turning one record's hledger field values into a journal entry.
//!
//! The entry is written as journal text and read back by Ledgeline's own
//! journal parser, which already reads amounts, amount expressions, costs,
//! balance assertions and assignments, posting dates and tags as hledger
//! does. hledger reads CSV amounts with its journal amount parser too, so
//! the two meet in the same place.
//!
//! What hledger was seen to do with the values:
//!
//! - **Amounts.** For posting N: `amountN`, `amountN-in`, `amountN-out`, and
//!   for postings 1 and 2 also `amount`, `amount-in`, `amount-out` (for
//!   posting 2 only while posting 1 is not a `(virtual)` one). Empty values
//!   are ignored. If any numbered field has a value, the unnumbered ones are
//!   dropped. Of what is left, zeros are dropped unless all are zero (then
//!   the first is kept); two non-zero values are an error. An `-out` value is
//!   negated, and an unnumbered value on posting 2 is negated and converted
//!   to its cost.
//! - **Signs**, for a value with no arithmetic operator: a leading `+` goes,
//!   `(X)` is `-X`, two negatives cancel (`--X`, `-(X)`), and a lone sign is
//!   an empty value. A value with an operator is an amount expression.
//! - **Currency**: `currencyN`, else `currency`, gives a commodity to an
//!   amount (or plain-number expression's result) that has none: a bare
//!   symbol goes on the left, with a space only when the value ends in one; a
//!   dummy amount (`1 USD`) shows the side and spacing.
//! - **Accounts**: an assigned but empty `accountN` drops the posting; an
//!   unassigned one with an amount or balance is `expenses:unknown`, or
//!   `income:unknown` when the amount is negative. An account name with two
//!   spaces, a tab or an empty part is an error.
//! - **Text**: a description's line breaks become spaces and its `;` become
//!   `.,`; a code's `)` become `]`; a literal `\n` in a comment starts a new
//!   comment line.
//! - **Dates**: `date` and an assigned `date2` must both read as dates, so an
//!   empty `date2` is an error.
//! - **`each row`** postings (see [`super::each_row`]) come after the
//!   numbered ones and read their amounts, accounts and balances the same
//!   way, from the unnumbered names and without their special cases.

use super::ExecError;
use super::eval::{Formats, Values};
use super::program::Program;
use crate::journal_text::empty_code_needed;
use crate::model::{Amount, AmountStyle, Commodity, CommoditySide, CostKind, Status};
use crate::rules::BalanceType;

/// The highest posting number a rules file can assign.
const MAX_POSTINGS: u8 = 99;

/// One amount value, read.
#[derive(Debug, Clone)]
struct Value {
    /// The value, for zero and sign tests and cost conversion.
    amount: Amount,
    /// Text for the entry when it was an expression, so the journal parser
    /// evaluates (and rounds) it exactly as written.
    expr: Option<String>,
}

/// The pieces of one generated entry.
pub struct Entry {
    /// The journal text, ending in a newline.
    pub text: String,
    /// The transaction date, `YYYY-MM-DD`.
    pub date: String,
    /// Whether the description had a `;`, written as `.,`.
    pub replaced_semicolon: bool,
    /// Whether the code had a `)`, written as `]`.
    pub replaced_paren: bool,
}

/// Build the entry for one record.
///
/// # Errors
///
/// An [`ExecError`] (without the record attached; the caller adds it) for a
/// date that can't be read, an amount hledger would refuse, or an account
/// name it would reject.
pub fn entry(
    program: &Program,
    formats: &Formats,
    values: &mut Values<'_>,
) -> Result<Entry, ExecError> {
    let mark = program.settings.decimal_mark.unwrap_or('.');
    let date_text = values.get("date")?.unwrap_or_default();
    let date = read_date(program, formats, values, "date", date_text.trim())?;
    // An assigned date2 must be a date, even an empty one (as in hledger).
    let date2 = match values.get("date2")? {
        Some(text) => Some(read_date(program, formats, values, "date2", text.trim())?),
        None => None,
    };
    let status = values.get("status")?.unwrap_or_default();
    let status = status.trim();
    if !matches!(status, "" | "*" | "!") {
        return Err(field_error(
            values,
            "status",
            format!("`{status}` is not a status (use *, ! or nothing)"),
        ));
    }
    let code = values.get("code")?.unwrap_or_default();
    let replaced_paren = code.contains(')');
    let code = code.trim().replace(')', "]").replace(['\n', '\r'], " ");
    let description = values.get("description")?.unwrap_or_default();
    let replaced_semicolon = description.contains(';');
    let description = self::description(&description);
    let comment = comment_text(&values.get("comment")?.unwrap_or_default());

    let mut text = date.clone();
    if let Some(date2) = &date2 {
        text.push('=');
        text.push_str(date2);
    }
    if !status.is_empty() {
        text.push(' ');
        text.push_str(status);
    }
    let mark_read = match status {
        "*" => Status::Cleared,
        "!" => Status::Pending,
        _ => Status::Unmarked,
    };
    if !code.is_empty() || empty_code_needed(mark_read, &description) {
        text.push_str(" (");
        text.push_str(&code);
        text.push(')');
    }
    if !description.is_empty() {
        text.push(' ');
        text.push_str(&description);
    }
    push_comment(&mut text, &comment);

    let p1_virtual = values
        .get("account1")?
        .is_some_and(|a| a.trim().starts_with('('));
    // The unnumbered amount fields can make postings 1 and 2; any other needs
    // a field with its number.
    let mut numbers = values.field_numbers();
    numbers.extend([1, 2]);
    for n in numbers.range(1..=MAX_POSTINGS).copied() {
        if let Some(line) = posting(program, mark, values, n, p1_virtual)? {
            text.push_str(&line);
        }
    }
    if let Some(each) = &program.each_row {
        let group = values.group();
        super::each_row::postings(program, formats, each, group, &mut |fields, number, row| {
            if let Some(line) = row_posting(program, mark, fields, number, row)? {
                text.push_str(&line);
            }
            Ok(())
        })?;
    }
    Ok(Entry {
        text,
        date,
        replaced_semicolon,
        replaced_paren,
    })
}

fn field_error(values: &Values<'_>, field: &str, message: String) -> ExecError {
    match values.assignment(field) {
        Some(assignment) => ExecError::at_rule(&assignment.loc, message),
        None => ExecError::plain(message),
    }
}

fn read_date(
    program: &Program,
    formats: &Formats,
    values: &Values<'_>,
    field: &str,
    text: &str,
) -> Result<String, ExecError> {
    formats.date(text).map(super::dates::iso).ok_or_else(|| {
        let message = match &program.settings.date_format {
            Some((format, _)) => {
                format!("could not parse \"{text}\" as a date using date format \"{}\"", format.trim_end())
            }
            None => format!(
                "could not parse \"{text}\" as a date (without a date-format rule, dates must look like \
                 YYYY-MM-DD, YYYY/MM/DD or YYYY.MM.DD)"
            ),
        };
        field_error(values, field, message)
    })
}

fn description(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .replace(';', ".,")
}

/// A comment's lines: a literal `\n` (backslash, n) and a real line break
/// both start a new one.
fn comment_text(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.replace("\\n", "\n")
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

/// Append a comment: its first line after the entry's text, the rest on
/// lines of their own; then end the line.
fn push_comment(text: &mut String, comment: &[String]) {
    let mut lines = comment.iter();
    if let Some(first) = lines.next()
        && !first.trim().is_empty()
    {
        text.push_str("  ; ");
        text.push_str(first);
    }
    text.push('\n');
    for line in lines {
        text.push_str("    ; ");
        text.push_str(line);
        text.push('\n');
    }
}

/// The amount fields that can give posting `n` a value.
fn amount_fields(n: u8, p1_virtual: bool) -> Vec<(String, bool)> {
    let mut fields: Vec<(String, bool)> = ["", "-in", "-out"]
        .iter()
        .map(|suffix| (format!("amount{n}{suffix}"), true))
        .collect();
    if n == 1 || (n == 2 && !p1_virtual) {
        fields.extend(["amount", "amount-in", "amount-out"].map(|f| (f.to_string(), false)));
    }
    fields
}

/// What a posting's fields came to, before they are read as amounts.
struct Fields {
    /// Each assigned, non-empty amount value: its field, whether it is a
    /// numbered field (which beats the unnumbered ones), and its text.
    amounts: Vec<(String, bool, String)>,
    /// The balance field and its value, when assigned and not empty.
    balance: Option<(String, String)>,
    /// The account field and its value, `None` when no rule assigns one.
    account: (String, Option<String>),
    comment: String,
    /// The currency field and its value, when not empty.
    currency: Option<(String, String)>,
    /// An unnumbered amount here is the other side of posting 1: negated
    /// and converted to its cost.
    second: bool,
}

fn posting(
    program: &Program,
    mark: char,
    values: &mut Values<'_>,
    n: u8,
    p1_virtual: bool,
) -> Result<Option<String>, ExecError> {
    let currency = match values.get(&format!("currency{n}"))? {
        Some(c) if !c.trim().is_empty() => Some((format!("currency{n}"), c)),
        _ => values
            .get("currency")?
            .filter(|c| !c.trim().is_empty())
            .map(|c| (format!("currency{n}"), c)),
    };
    let mut amounts = Vec::new();
    for (field, numbered) in amount_fields(n, p1_virtual) {
        if let Some(raw) = values.get(&field)?
            && !raw.trim().is_empty()
        {
            amounts.push((field, numbered, raw.trim().to_string()));
        }
    }
    let balance = values
        .get(&format!("balance{n}"))?
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| (format!("balance{n}"), raw.trim().to_string()));
    let fields = Fields {
        amounts,
        balance,
        account: (format!("account{n}"), values.get(&format!("account{n}"))?),
        comment: values.get(&format!("comment{n}"))?.unwrap_or_default(),
        currency,
        second: n == 2,
    };
    finish(
        program,
        mark,
        fields,
        &format!("posting {n}"),
        &|field, message| field_error(values, field, message),
    )
}

/// Posting `number` of row `row`'s `each row` postings.
fn row_posting(
    program: &Program,
    mark: char,
    values: &mut super::each_row::PostingValues<'_, '_>,
    number: usize,
    row: usize,
) -> Result<Option<String>, ExecError> {
    let mut amounts = Vec::new();
    for field in ["amount", "amount-in", "amount-out"] {
        if let Some(raw) = values.get(field)?
            && !raw.trim().is_empty()
        {
            amounts.push((field.to_string(), true, raw.trim().to_string()));
        }
    }
    let balance = values
        .get("balance")?
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| ("balance".to_string(), raw.trim().to_string()));
    let fields = Fields {
        amounts,
        balance,
        account: ("account".to_string(), values.get("account")?),
        comment: values.get("comment")?.unwrap_or_default(),
        currency: values.currency()?.map(|c| ("currency".to_string(), c)),
        second: false,
    };
    let what = format!("each row posting {number}, row {row}");
    finish(
        program,
        mark,
        fields,
        &what,
        &|field, message| match values.assignment(field) {
            Some(assignment) => ExecError::at_rule(&assignment.loc, message),
            None => ExecError::plain(message),
        },
    )
}

/// A posting line from its fields, or `None` when it has no account (one
/// assigned empty, or none and nothing else). `what` names the posting in
/// messages, and `fail` makes an error about a field.
fn finish(
    program: &Program,
    mark: char,
    fields: Fields,
    what: &str,
    fail: &dyn Fn(&str, String) -> ExecError,
) -> Result<Option<String>, ExecError> {
    let decimal_mark = program.settings.decimal_mark;
    let currency = fields
        .currency
        .map(|(field, c)| currency_spec(&c, decimal_mark).map_err(|message| fail(&field, message)))
        .transpose()?;

    // The amount.
    let mut candidates: Vec<(String, bool, Value)> = Vec::new();
    for (field, numbered, raw) in fields.amounts {
        let Some(value) =
            read_value(&raw, decimal_mark).map_err(|message| fail(&field, message))?
        else {
            continue;
        };
        candidates.push((field, numbered, value));
    }
    if candidates.iter().any(|(_, numbered, _)| *numbered) {
        candidates.retain(|(_, numbered, _)| *numbered);
    }
    let nonzero: Vec<_> = candidates
        .iter()
        .filter(|(_, _, v)| !v.amount.quantity.is_zero())
        .cloned()
        .collect();
    let chosen = if nonzero.is_empty() {
        candidates.into_iter().next()
    } else if nonzero.len() == 1 {
        nonzero.into_iter().next()
    } else {
        let names: Vec<&str> = nonzero.iter().map(|(f, _, _)| f.as_str()).collect();
        return Err(fail(
            names[0],
            format!(
                "more than one non-zero amount was assigned for {what} ({}); assign just one, \
                 perhaps with an if rule",
                names.join(", ")
            ),
        ));
    };
    let amount = chosen.map(|(field, numbered, value)| {
        let value = with_currency(value, currency.as_ref(), decimal_mark);
        let value = if field.ends_with("-out") {
            negate(value)
        } else {
            value
        };
        if !numbered && fields.second {
            to_cost(negate(value))
        } else {
            value
        }
    });

    // The balance.
    let balance = match fields.balance {
        Some((field, raw)) => read_value(&raw, decimal_mark)
            .map_err(|message| fail(&field, message))?
            .map(|value| with_currency(value, currency.as_ref(), decimal_mark)),
        None => None,
    };

    // The account.
    let (account_field, account) = fields.account;
    let account = match account {
        Some(account) => {
            let account = account.trim().to_string();
            if account.is_empty() {
                return Ok(None);
            }
            check_account(&account).map_err(|message| {
                fail(
                    &account_field,
                    format!(
                        "could not use \"{account}\" as the account name for {what}: {message}"
                    ),
                )
            })?;
            account
        }
        None if amount.is_some() || balance.is_some() => {
            let negative = amount
                .as_ref()
                .is_some_and(|v| v.amount.quantity.mantissa < 0);
            if negative {
                "income:unknown"
            } else {
                "expenses:unknown"
            }
            .to_string()
        }
        None => return Ok(None),
    };

    let mut line = format!("    {account}");
    if let Some(value) = &amount {
        line.push_str("  ");
        line.push_str(&render_value(value, mark));
    }
    if let Some(value) = &balance {
        line.push_str(if amount.is_some() { " " } else { "  " });
        line.push_str(match program.settings.balance_type {
            None | Some(BalanceType::Simple) => "= ",
            Some(BalanceType::Inclusive) => "=* ",
            Some(BalanceType::Total) => "== ",
            Some(BalanceType::TotalInclusive) => "==* ",
        });
        line.push_str(&render_value(value, mark));
    }
    push_comment(&mut line, &comment_text(&fields.comment));
    Ok(Some(line))
}

/// Why an account name can't be used, if it can't.
fn check_account(account: &str) -> Result<(), String> {
    if account.contains("  ") || account.contains('\t') {
        return Err("it contains two spaces or a tab, which would end the account name".into());
    }
    if account.contains(['\n', '\r']) {
        return Err("it contains a line break".into());
    }
    let bare = account
        .strip_prefix('(')
        .and_then(|a| a.strip_suffix(')'))
        .or_else(|| account.strip_prefix('[').and_then(|a| a.strip_suffix(']')))
        .unwrap_or(account);
    if bare.split(':').any(|part| part.trim().is_empty()) {
        return Err(format!("account name \"{bare}\" has an empty part"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Amount values
// ---------------------------------------------------------------------------

/// A value with hledger's sign conventions applied: a leading `+` dropped,
/// parentheses read as negative, double negatives cancelled. `None` when
/// nothing is left (a lone sign or `()`).
pub fn simplify_sign(text: &str) -> Option<String> {
    let mut t = text.trim();
    if let Some(rest) = t.strip_prefix('+') {
        t = rest.trim_start();
    }
    let mut negative = false;
    if let Some(rest) = t.strip_prefix('-') {
        negative = !negative;
        t = rest.trim_start();
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        negative = !negative;
        t = inner.trim();
        if let Some(rest) = t.strip_prefix('-') {
            negative = !negative;
            t = rest.trim_start();
        }
    }
    if let Some(rest) = t.strip_prefix('-') {
        negative = !negative;
        t = rest.trim_start();
    }
    if t.is_empty() {
        return None;
    }
    Some(if negative {
        format!("-{t}")
    } else {
        t.to_string()
    })
}

/// Whether a value holds an arithmetic operator: `*`, `/`, or a `+`/`-` that
/// is not a leading sign, a sign after a commodity symbol, or an exponent's.
fn is_expression(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '*' | '/' => return true,
            '+' | '-' => {
                let before = chars[..i].iter().rev().find(|c| !c.is_whitespace());
                let after = chars.get(i + 1);
                let exponent = matches!(chars.get(i.wrapping_sub(1)), Some('e' | 'E'))
                    && i >= 2
                    && chars[i - 2].is_ascii_digit()
                    && after.is_some_and(char::is_ascii_digit);
                let sign = match before {
                    None => true,
                    Some(b) => {
                        matches!(b, '(' | '+' | '-' | '*' | '/' | '@')
                            || (!b.is_ascii_digit() && *b != ')' && *b != '.' && *b != ',')
                    }
                };
                if !(sign || exponent) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// The value of one amount field, or `None` when it is empty once its sign
/// is simplified.
fn read_value(raw: &str, decimal_mark: Option<char>) -> Result<Option<Value>, String> {
    let (primary, cost) = split_cost(raw);
    if is_expression(primary) || cost.is_some_and(is_expression) {
        let (amount, _) = crate::parse::read_standalone_amount(raw, decimal_mark)
            .map_err(|_| format!("could not parse \"{raw}\" as an amount"))?;
        return Ok(Some(Value {
            amount,
            expr: Some(raw.to_string()),
        }));
    }
    let Some(simplified) = simplify_sign(primary) else {
        return Ok(None);
    };
    let text = match cost {
        Some(cost) => format!("{simplified} {cost}"),
        None => simplified,
    };
    let (amount, _) = crate::parse::read_standalone_amount(&text, decimal_mark)
        .map_err(|_| format!("could not parse \"{raw}\" as an amount"))?;
    Ok(Some(Value { amount, expr: None }))
}

/// `raw` split at its top-level cost marker: the amount, and `@ …`/`@@ …`.
fn split_cost(raw: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    for (at, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '@' if !quoted => return (raw[..at].trim(), Some(raw[at..].trim())),
            _ => {}
        }
    }
    (raw.trim(), None)
}

/// A currency rule's value: a bare symbol, which goes on the left (with a
/// space when the value ends in one), or a dummy amount whose symbol, side and
/// spacing are used.
fn currency_spec(
    raw: &str,
    decimal_mark: Option<char>,
) -> Result<(Commodity, CommoditySide, bool), String> {
    let spaced = raw.ends_with([' ', '\t']);
    let raw = raw.trim();
    // A quoted symbol may hold digits (`"XY 1"`); it is still a symbol.
    if let Some(symbol) = raw
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .filter(|symbol| !symbol.contains('"'))
    {
        return Ok((Commodity(symbol.to_string()), CommoditySide::Left, spaced));
    }
    if raw.chars().any(|c| c.is_ascii_digit()) {
        let (amount, _) = crate::parse::read_standalone_amount(raw, decimal_mark)
            .map_err(|_| format!("could not read the currency \"{raw}\""))?;
        return Ok((amount.commodity, amount.style.side, amount.style.spaced));
    }
    Ok((Commodity(raw.to_string()), CommoditySide::Left, spaced))
}

/// `value` with the currency rule's commodity, when it has none of its own.
/// A plain-number expression is worked out first, as hledger does: `800.00
/// * 0.05` with currency EUR is EUR40.00.
fn with_currency(
    value: Value,
    currency: Option<&(Commodity, CommoditySide, bool)>,
    decimal_mark: Option<char>,
) -> Value {
    let Some((commodity, side, spaced)) = currency else {
        return value;
    };
    if !value.amount.commodity.0.is_empty() {
        return value;
    }
    let mut amount = match &value.expr {
        Some(expr) => evaluate_alone(expr, decimal_mark).unwrap_or(value.amount),
        None => value.amount,
    };
    amount.commodity = commodity.clone();
    amount.style.side = *side;
    amount.style.spaced = *spaced;
    Value { amount, expr: None }
}

/// A plain-number expression's value, rounded as the journal parser rounds
/// it in an entry of its own.
fn evaluate_alone(expr: &str, decimal_mark: Option<char>) -> Option<Amount> {
    let header = decimal_mark
        .map(|mark| format!("decimal-mark {mark}\n"))
        .unwrap_or_default();
    let text = format!("{header}2000-01-01\n    a  {expr}\n    b\n");
    let journal = crate::parse::parse_journal(&text, "expression.journal").ok()?;
    journal
        .transactions
        .first()?
        .postings
        .first()?
        .amounts
        .first()
        .cloned()
}

fn negate(value: Value) -> Value {
    let mut amount = value.amount;
    amount.quantity = amount.quantity.neg().unwrap_or(amount.quantity);
    if let Some(cost) = amount.cost.as_mut()
        && cost.kind == CostKind::Total
    {
        cost.amount.quantity = cost.amount.quantity.neg().unwrap_or(cost.amount.quantity);
    }
    Value {
        amount,
        expr: value.expr.map(|expr| format!("-({expr})")),
    }
}

/// The value converted to its cost, when it has one.
fn to_cost(value: Value) -> Value {
    let Some(cost) = value.amount.cost.clone() else {
        return value;
    };
    let quantity = match cost.kind {
        CostKind::Unit => value
            .amount
            .quantity
            .mul(cost.amount.quantity)
            .unwrap_or(cost.amount.quantity),
        CostKind::Total => {
            let total = cost.amount.quantity.abs().unwrap_or(cost.amount.quantity);
            if value.amount.quantity.mantissa < 0 {
                total.neg().unwrap_or(total)
            } else {
                total
            }
        }
    };
    let mut amount = cost.amount;
    amount.quantity = quantity;
    amount.cost = None;
    Value { amount, expr: None }
}

fn render_value(value: &Value, mark: char) -> String {
    match &value.expr {
        Some(expr) => expr.clone(),
        None => render_amount(&value.amount, mark),
    }
}

/// An amount as journal text, every digit kept, with `mark` as its decimal
/// mark and no digit groups.
fn render_amount(amount: &Amount, mark: char) -> String {
    // Every digit of the quantity, and the places its style shows.
    let places = amount.quantity.places.max(amount.style.precision);
    let style = AmountStyle {
        precision: places,
        decimal_mark: Some(mark),
        digit_groups: None,
        ..amount.style.clone()
    };
    let number = crate::display::format_dec(amount.quantity, &style, places);
    let symbol = &amount.commodity.0;
    let symbol = if symbol.chars().all(crate::parse::is_commodity_char) {
        symbol.clone()
    } else {
        format!("\"{symbol}\"")
    };
    let space = if amount.style.spaced { " " } else { "" };
    let mut out = if amount.commodity.0.is_empty() {
        number
    } else {
        match amount.style.side {
            CommoditySide::Left => format!("{symbol}{space}{number}"),
            CommoditySide::Right => format!("{number}{space}{symbol}"),
        }
    };
    if let Some(cost) = &amount.cost {
        out.push_str(match cost.kind {
            CostKind::Unit => " @ ",
            CostKind::Total => " @@ ",
        });
        out.push_str(&render_amount(&cost.amount, mark));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_conventions() {
        assert_eq!(simplify_sign("(5)").as_deref(), Some("-5"));
        assert_eq!(simplify_sign("-(6)").as_deref(), Some("6"));
        assert_eq!(simplify_sign("--7").as_deref(), Some("7"));
        assert_eq!(simplify_sign("+8").as_deref(), Some("8"));
        assert_eq!(simplify_sign("-"), None);
        assert_eq!(simplify_sign("()"), None);
        assert_eq!(simplify_sign("$-5").as_deref(), Some("$-5"));
    }

    #[test]
    fn expressions_are_told_apart_from_signs() {
        assert!(!is_expression("-5"));
        assert!(!is_expression("$-5"));
        assert!(!is_expression("USD -5"));
        assert!(!is_expression("1e-5"));
        assert!(!is_expression("-(6)"));
        assert!(is_expression("5 + 2"));
        assert!(is_expression("-(₹15000 + ₹2.25)"));
        assert!(is_expression("800.00 * 0.05"));
        assert!(is_expression("-5 - $2"));
    }

    #[test]
    fn a_currency_is_a_symbol_or_a_dummy_amount() {
        let symbol = |raw: &str| {
            let (commodity, side, spaced) = currency_spec(raw, None).expect("reads");
            (commodity.0, side, spaced)
        };
        assert_eq!(symbol("EUR"), ("EUR".into(), CommoditySide::Left, false));
        // Quoted, with a digit and a space in it, as hledger reads it.
        assert_eq!(
            symbol("\"XY 1\""),
            ("XY 1".into(), CommoditySide::Left, false)
        );
        assert_eq!(symbol("1 EUR"), ("EUR".into(), CommoditySide::Right, true));
        // hledger puts the value straight in front of the amount, so a space
        // after the symbol is kept.
        assert_eq!(symbol("EUR "), ("EUR".into(), CommoditySide::Left, true));
        assert_eq!(symbol(" EUR"), ("EUR".into(), CommoditySide::Left, false));
        assert_eq!(
            symbol("\"XY 1\" "),
            ("XY 1".into(), CommoditySide::Left, true)
        );
    }

    #[test]
    fn account_names_are_checked() {
        assert!(check_account("assets    1").is_err());
        assert!(check_account("expenses:").is_err());
        assert!(check_account("(assets:bank)").is_ok());
        assert!(check_account("a:b c").is_ok());
    }

    #[test]
    fn descriptions_and_comments() {
        assert_eq!(
            description("Flubber Co\n\n\nCo\nCo\n\n"),
            "Flubber Co Co Co"
        );
        assert_eq!(description("a; b"), "a., b");
        assert_eq!(
            comment_text("ttag:tval\\nttag2:"),
            vec!["ttag:tval", "ttag2:"]
        );
    }
}
