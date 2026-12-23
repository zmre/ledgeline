//! Field values: the text after a field name in an assignment, with its
//! `%field` references, `\N` match groups and `%{...}` expressions.
//!
//! What hledger was seen to do:
//!
//! - `%NAME` and `%N` take the CSV value with its outer whitespace removed.
//!   A name is letters, digits, `_` and `-`, compared without regard to case;
//!   one the `fields` list does not have (and a column the record does not
//!   have) gives nothing, so `50%off` reads `50`. `%(NAME)` keeps a name
//!   apart from the text after it. A `%` not followed by a name is itself.
//! - After a `merge`, `NAME_N` is row N's value, unless `NAME_N` is itself a
//!   declared name.
//! - `\N` is match group N of the `if` rule that matched (empty when there is
//!   none).
//! - `%{...}` calls the built-in functions; a bare hledger field name there
//!   is that field's value (see [`super::eval`]). Mistakes in an expression
//!   are found when the rules are read.

use super::regex::HRegex;

/// A parsed field value.
#[derive(Debug, Clone)]
pub struct Template {
    pub(crate) parts: Vec<Part>,
}

#[derive(Debug, Clone)]
pub(crate) enum Part {
    Text(String),
    Csv(FieldRef),
    Group(usize),
    Expr(Expr),
}

/// A reference to a CSV field: a name or 1-based column, and a merged row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldRef {
    /// The name or number as written, lowercased.
    pub name: String,
    /// The name as written, for messages.
    pub written: String,
}

/// A `%{...}` expression.
#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Call(Func, Vec<Expr>),
    Csv(FieldRef),
    Hledger(String),
    Str(String),
    Num(i64),
    Group(usize),
}

/// The built-in functions.
#[derive(Debug, Clone)]
pub(crate) enum Func {
    Upper,
    Lower,
    Capitalize,
    Trim,
    Negate,
    Abs,
    Concat,
    Join,
    Default,
    Replace(Box<HRegex>),
    Substr,
}

/// A problem in a value, at a 0-based character column within it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    pub column: usize,
    pub message: String,
}

const FUNCTIONS: &str = "upper, lower, capitalize, capitalise, trim, negate, abs, concat, join, default, replace, substr";

impl Template {
    /// Parse an assignment's value.
    ///
    /// # Errors
    ///
    /// A [`TemplateError`] for a malformed `%{...}` expression, an unknown
    /// function or hledger field, or a wrong number of arguments.
    pub fn parse(text: &str) -> Result<Self, TemplateError> {
        let chars: Vec<char> = text.chars().collect();
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut at = 0;
        while at < chars.len() {
            let c = chars[at];
            if c == '%' && chars.get(at + 1) == Some(&'{') {
                let mut parser = ExprParser {
                    chars: &chars,
                    at: at + 2,
                };
                let expr = parser.expr()?;
                parser.spaces();
                if chars.get(parser.at) != Some(&'}') {
                    return Err(parser.error("expected `}`"));
                }
                flush(&mut literal, &mut parts);
                parts.push(Part::Expr(expr));
                at = parser.at + 1;
                continue;
            }
            if c == '%' {
                if chars.get(at + 1) == Some(&'(')
                    && let Some(close) = chars[at + 2..].iter().position(|c| *c == ')')
                {
                    let name: String = chars[at + 2..at + 2 + close].iter().collect();
                    flush(&mut literal, &mut parts);
                    parts.push(Part::Csv(FieldRef::new(&name)));
                    at += close + 3;
                    continue;
                }
                let len = name_len(&chars[at + 1..]);
                if len > 0 {
                    let name: String = chars[at + 1..at + 1 + len].iter().collect();
                    flush(&mut literal, &mut parts);
                    parts.push(Part::Csv(FieldRef::new(&name)));
                    at += 1 + len;
                    continue;
                }
            }
            if c == '\\'
                && let Some(digit) = chars.get(at + 1).and_then(|d| d.to_digit(10))
            {
                flush(&mut literal, &mut parts);
                parts.push(Part::Group(digit as usize));
                at += 2;
                continue;
            }
            literal.push(c);
            at += 1;
        }
        flush(&mut literal, &mut parts);
        Ok(Self { parts })
    }

    /// The hledger fields this value reads through `%{...}`.
    pub(crate) fn hledger_refs(&self) -> Vec<String> {
        let mut out = Vec::new();
        for part in &self.parts {
            if let Part::Expr(expr) = part {
                expr.hledger_refs(&mut out);
            }
        }
        out
    }

    /// Whether the value uses a match group.
    pub(crate) fn uses_groups(&self) -> bool {
        self.parts.iter().any(|part| match part {
            Part::Group(_) => true,
            Part::Expr(expr) => expr.uses_groups(),
            _ => false,
        })
    }
}

impl FieldRef {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            name: name.trim().to_lowercase(),
            written: name.trim().to_string(),
        }
    }

    /// The name split at a `_N` row suffix (`amount_2` is `("amount", 2)`),
    /// as hledger splits it: a base that isn't empty, then only digits, N at
    /// least 1.
    pub(crate) fn row_suffix(&self) -> Option<(&str, usize)> {
        let (base, row) = self.name.rsplit_once('_')?;
        if base.is_empty() || row.is_empty() || !row.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        row.parse::<usize>()
            .ok()
            .filter(|row| *row >= 1)
            .map(|row| (base, row))
    }

    /// The row of a merged record this names (1-based): N for a `_N` suffix
    /// (`%amount_2`), unless `fields` declares the whole name, which is then
    /// just that field, on row 1. The suffix's base need not be declared. This
    /// is the test hledger's warnings use.
    pub(crate) fn row(&self, fields: &[String]) -> usize {
        if fields.contains(&self.name) {
            return 1;
        }
        self.row_suffix().map_or(1, |(_, row)| row)
    }
}

impl Template {
    /// The value's parts as `merge by` references: each a whole `%field` or
    /// `%{...}`, separated by spaces. `None` for anything else.
    pub(crate) fn as_references(&self) -> Option<Vec<Template>> {
        let mut out = Vec::new();
        let mut separated = true;
        for part in &self.parts {
            match part {
                Part::Text(text) if text.chars().all(char::is_whitespace) => separated = true,
                Part::Csv(_) | Part::Expr(_) if separated => {
                    out.push(Template {
                        parts: vec![part.clone()],
                    });
                    separated = false;
                }
                _ => return None,
            }
        }
        Some(out)
    }

    /// The CSV fields the value reads, `%{...}` expressions included.
    pub(crate) fn csv_refs(&self) -> Vec<&FieldRef> {
        let mut out = Vec::new();
        for part in &self.parts {
            match part {
                Part::Csv(field) => out.push(field),
                Part::Expr(expr) => expr.csv_refs(&mut out),
                Part::Text(_) | Part::Group(_) => {}
            }
        }
        out
    }

    /// Whether the value reads an hledger field (`%{description}`) or a match
    /// group.
    pub(crate) fn reads_beyond_csv(&self) -> bool {
        !self.hledger_refs().is_empty() || self.uses_groups()
    }
}

impl Expr {
    fn hledger_refs(&self, out: &mut Vec<String>) {
        match self {
            Self::Hledger(name) => out.push(name.clone()),
            Self::Call(_, args) => args.iter().for_each(|arg| arg.hledger_refs(out)),
            _ => {}
        }
    }

    fn csv_refs<'e>(&'e self, out: &mut Vec<&'e FieldRef>) {
        match self {
            Self::Csv(field) => out.push(field),
            Self::Call(_, args) => args.iter().for_each(|arg| arg.csv_refs(out)),
            _ => {}
        }
    }

    fn uses_groups(&self) -> bool {
        match self {
            Self::Group(_) => true,
            Self::Call(_, args) => args.iter().any(Self::uses_groups),
            _ => false,
        }
    }
}

fn flush(literal: &mut String, parts: &mut Vec<Part>) {
    if !literal.is_empty() {
        parts.push(Part::Text(std::mem::take(literal)));
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn name_len(chars: &[char]) -> usize {
    chars.iter().take_while(|c| is_name_char(**c)).count()
}

/// Whether `name` is an hledger field a `%{...}` expression may read: every
/// assignable field except the `-in`/`-out` amounts.
fn readable_hledger_field(name: &str) -> bool {
    match crate::rules::hledger_field(name) {
        Some(crate::rules::HledgerField::Control(_)) | None => false,
        Some(_) => !name.ends_with("-in") && !name.ends_with("-out"),
    }
}

struct ExprParser<'c> {
    chars: &'c [char],
    at: usize,
}

impl ExprParser<'_> {
    fn error(&self, message: &str) -> TemplateError {
        TemplateError {
            column: self.at,
            message: message.to_string(),
        }
    }

    fn spaces(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn expr(&mut self) -> Result<Expr, TemplateError> {
        self.spaces();
        let start = self.at;
        let Some(&c) = self.chars.get(self.at) else {
            return Err(self.error("unexpected end of the expression"));
        };
        match c {
            '"' => {
                self.at += 1;
                let mut text = String::new();
                loop {
                    match self.chars.get(self.at) {
                        None => return Err(self.error("a quoted text is never closed")),
                        Some('"') => {
                            self.at += 1;
                            break;
                        }
                        // `\"` and `\\` are the only escapes; any other
                        // backslash is kept (checked on hledger 2).
                        Some('\\') if matches!(self.chars.get(self.at + 1), Some('"' | '\\')) => {
                            text.push(self.chars[self.at + 1]);
                            self.at += 2;
                        }
                        Some(&other) => {
                            text.push(other);
                            self.at += 1;
                        }
                    }
                }
                Ok(Expr::Str(text))
            }
            '%' => {
                self.at += 1;
                let len = name_len(&self.chars[self.at..]);
                if len == 0 {
                    return Err(self.error("expected a field name after `%`"));
                }
                let name: String = self.chars[self.at..self.at + len].iter().collect();
                self.at += len;
                Ok(Expr::Csv(FieldRef::new(&name)))
            }
            '\\' => {
                let digit = self
                    .chars
                    .get(self.at + 1)
                    .and_then(|d| d.to_digit(10))
                    .ok_or_else(|| self.error("expected a match group number after `\\`"))?;
                self.at += 2;
                Ok(Expr::Group(digit as usize))
            }
            '-' | '0'..='9' => {
                self.at += 1;
                while self.chars.get(self.at).is_some_and(char::is_ascii_digit) {
                    self.at += 1;
                }
                let text: String = self.chars[start..self.at].iter().collect();
                text.parse().map(Expr::Num).map_err(|_| TemplateError {
                    column: start,
                    message: format!("`{text}` is not a number"),
                })
            }
            c if c.is_alphabetic() => {
                let len = name_len(&self.chars[self.at..]);
                let name: String = self.chars[self.at..self.at + len].iter().collect();
                self.at += len;
                self.spaces();
                if self.chars.get(self.at) == Some(&'(') {
                    self.at += 1;
                    let args = self.arguments()?;
                    return call(&name, args, start);
                }
                let lower = name.to_lowercase();
                if readable_hledger_field(&lower) {
                    Ok(Expr::Hledger(if lower == "balance" {
                        "balance1".into()
                    } else {
                        lower
                    }))
                } else {
                    Err(TemplateError {
                        column: start,
                        message: format!(
                            "unknown hledger field \"{name}\"; to refer to a CSV field, write %{name}"
                        ),
                    })
                }
            }
            _ => Err(self.error(&format!("unexpected {c:?}"))),
        }
    }

    fn arguments(&mut self) -> Result<Vec<Expr>, TemplateError> {
        let mut args = Vec::new();
        self.spaces();
        if self.chars.get(self.at) == Some(&')') {
            self.at += 1;
            return Ok(args);
        }
        loop {
            args.push(self.expr()?);
            self.spaces();
            match self.chars.get(self.at) {
                Some(',') => self.at += 1,
                Some(')') => {
                    self.at += 1;
                    return Ok(args);
                }
                Some(c) => {
                    return Err(self.error(&format!("unexpected {c:?}, expecting `)` or `,`")));
                }
                None => return Err(self.error("expected `)`")),
            }
        }
    }
}

fn call(name: &str, args: Vec<Expr>, column: usize) -> Result<Expr, TemplateError> {
    let fail = |message: String| TemplateError { column, message };
    let arity = |min: usize, max: Option<usize>| -> Result<(), TemplateError> {
        let n = args.len();
        if n < min || max.is_some_and(|max| n > max) {
            let wanted = match max {
                Some(max) if max == min => {
                    format!("{min} argument{}", if min == 1 { "" } else { "s" })
                }
                Some(max) => format!("{min} to {max} arguments"),
                None => format!("at least {min} argument{}", if min == 1 { "" } else { "s" }),
            };
            return Err(fail(format!("{name} takes {wanted}, but was given {n}")));
        }
        Ok(())
    };
    let func = match name.to_lowercase().as_str() {
        "upper" => (arity(1, Some(1))?, Func::Upper).1,
        "lower" => (arity(1, Some(1))?, Func::Lower).1,
        "capitalize" | "capitalise" => (arity(1, Some(1))?, Func::Capitalize).1,
        "trim" => (arity(1, Some(1))?, Func::Trim).1,
        "negate" => (arity(1, Some(1))?, Func::Negate).1,
        "abs" => (arity(1, Some(1))?, Func::Abs).1,
        "concat" => (arity(1, None)?, Func::Concat).1,
        "join" => (arity(1, None)?, Func::Join).1,
        "default" => (arity(1, None)?, Func::Default).1,
        "replace" => {
            arity(3, Some(3))?;
            let Expr::Str(pattern) = &args[1] else {
                return Err(fail(
                    "replace's regular expression must be double-quoted text".into(),
                ));
            };
            let regex = HRegex::compile(pattern).map_err(|error| fail(error.to_string()))?;
            Func::Replace(Box::new(regex))
        }
        "substr" => {
            arity(2, Some(3))?;
            match &args[1] {
                Expr::Num(0) => {
                    return Err(fail(
                        "substr's position should be a number other than 0".into(),
                    ));
                }
                Expr::Num(_) => {}
                _ => return Err(fail("substr's position must be a number".into())),
            }
            if let Some(length) = args.get(2)
                && !matches!(length, Expr::Num(n) if *n >= 0)
            {
                return Err(fail("substr's length must be a number, 0 or more".into()));
            }
            Func::Substr
        }
        _ => {
            return Err(fail(format!(
                "unknown function \"{name}\" (known functions: {FUNCTIONS})"
            )));
        }
    };
    Ok(Expr::Call(func, args))
}

// ---------------------------------------------------------------------------
// Function bodies
// ---------------------------------------------------------------------------

/// Apply a function to its evaluated arguments.
pub(crate) fn apply(func: &Func, args: &[Arg]) -> Result<String, String> {
    let text = |i: usize| args.get(i).map_or("", |a| a.text.as_str());
    Ok(match func {
        Func::Upper => text(0).to_uppercase(),
        Func::Lower => text(0).to_lowercase(),
        Func::Capitalize => capitalize(text(0)),
        Func::Trim => text(0).trim().to_string(),
        Func::Negate => {
            let (negative, unsigned) = signed(text(0));
            if negative || unsigned.is_empty() {
                unsigned
            } else {
                format!("-{unsigned}")
            }
        }
        Func::Abs => signed(text(0)).1,
        Func::Concat => args.iter().map(|a| a.text.as_str()).collect(),
        Func::Join => {
            let parts: Vec<&str> = args[1..]
                .iter()
                .map(|a| a.text.as_str())
                .filter(|t| !t.trim().is_empty())
                .collect();
            parts.join(text(0))
        }
        Func::Default => args
            .iter()
            .map(|a| a.text.as_str())
            .find(|t| !t.trim().is_empty())
            .unwrap_or("")
            .to_string(),
        Func::Replace(regex) => regex
            .replace_all(text(0), text(2))
            .map_err(|error| error.to_string())?,
        Func::Substr => {
            let chars: Vec<char> = text(0).chars().collect();
            let len = i64::try_from(chars.len()).unwrap_or(i64::MAX);
            let position = args.get(1).and_then(|a| a.number).unwrap_or(1);
            let start = if position > 0 {
                position - 1
            } else {
                (len + position).max(0)
            };
            let start = start.min(len);
            let end = match args.get(2).and_then(|a| a.number) {
                Some(length) => (start + length).min(len),
                None => len,
            };
            let (start, end) = (
                usize::try_from(start).unwrap_or(0),
                usize::try_from(end.max(start)).unwrap_or(0),
            );
            chars[start..end].iter().collect()
        }
    })
}

/// An evaluated argument: its text, and its value when it was a number.
pub(crate) struct Arg {
    pub text: String,
    pub number: Option<i64>,
}

fn capitalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word_start = true;
    for c in text.chars() {
        if c.is_whitespace() {
            out.push(c);
            word_start = true;
        } else if word_start {
            out.extend(c.to_uppercase());
            word_start = false;
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// Whether an amount's text is negative, and the text without its sign: a
/// leading `-`/`+`, one after a leading commodity symbol (`$-5`, `USD -5`),
/// or parentheses around the whole (`(5 USD)`) or after the symbol (`$(5)`).
fn signed(text: &str) -> (bool, String) {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('-') {
        return (true, rest.to_string());
    }
    if let Some(rest) = t.strip_prefix('+') {
        return (false, rest.to_string());
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        return (true, inner.to_string());
    }
    let symbol_len = t
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit() || matches!(c, '-' | '+' | '(' | '.' | ','))
        .map_or(t.len(), |(at, _)| at);
    let (symbol, rest) = t.split_at(symbol_len);
    if let Some(number) = rest.strip_prefix('-') {
        return (true, format!("{symbol}{number}"));
    }
    if let Some(number) = rest.strip_prefix('+') {
        return (false, format!("{symbol}{number}"));
    }
    if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        return (true, format!("{symbol}{inner}"));
    }
    (false, t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str) -> Vec<String> {
        Template::parse(text)
            .unwrap()
            .parts
            .iter()
            .map(|part| match part {
                Part::Text(t) => format!("T:{t}"),
                Part::Csv(f) => format!("F:{}", f.name),
                Part::Group(n) => format!("G:{n}"),
                Part::Expr(_) => "E".to_string(),
            })
            .collect()
    }

    #[test]
    fn references_groups_and_literals() {
        assert_eq!(
            parts("assets:%(type)checking"),
            ["T:assets:", "F:type", "T:checking"]
        );
        assert_eq!(parts("50%off"), ["T:50", "F:off"]);
        assert_eq!(parts("100% sure"), ["T:100% sure"]);
        assert_eq!(parts("%amount-in USD"), ["F:amount-in", "T: USD"]);
        assert_eq!(parts("%Cur_2"), ["F:cur_2"]);
        assert_eq!(parts(r"date:\1-01"), ["T:date:", "G:1", "T:-01"]);
        assert_eq!(parts("%{upper(%desc)}!"), ["E", "T:!"]);
    }

    #[test]
    fn expression_mistakes_are_found_when_read() {
        let err = |text: &str| Template::parse(text).unwrap_err().message;
        assert!(err("%{uper(%desc)}").contains("unknown function \"uper\""));
        assert_eq!(
            err("%{upper(%desc, %amt)}"),
            "upper takes 1 argument, but was given 2"
        );
        assert!(err("%{lower(%desc}").contains("unexpected '}'"));
        assert!(err("%{desc}").contains("unknown hledger field \"desc\""));
        assert!(err("%{substr(%card, 0)}").contains("other than 0"));
    }

    #[test]
    fn signs_for_negate_and_abs() {
        assert_eq!(signed("$-5"), (true, "$5".into()));
        assert_eq!(signed("USD -5"), (true, "USD 5".into()));
        assert_eq!(signed("(5 USD)"), (true, "5 USD".into()));
        assert_eq!(signed("-$1,000.50"), (true, "$1,000.50".into()));
        assert_eq!(signed("$(5)"), (true, "$5".into()));
        assert_eq!(signed("$+5"), (false, "$5".into()));
        assert_eq!(signed("5 USD"), (false, "5 USD".into()));
    }

    #[test]
    fn text_functions() {
        assert_eq!(capitalize("hello  wORLD o'neil-x"), "Hello  World O'neil-x");
        let arg = |t: &str| Arg {
            text: t.into(),
            number: t.parse().ok(),
        };
        let substr = |args: &[&str]| {
            apply(
                &Func::Substr,
                &args.iter().map(|a| arg(a)).collect::<Vec<_>>(),
            )
            .unwrap()
        };
        assert_eq!(substr(&["4111222233334444", "-4"]), "4444");
        assert_eq!(substr(&["4111222233334444", "-8", "4"]), "3333");
        assert_eq!(substr(&["4111222233334444", "-99", "3"]), "411");
        assert_eq!(substr(&["abc", "2"]), "bc");
        assert_eq!(substr(&["abc", "9"]), "");
        let join = apply(
            &Func::Join,
            &[arg(", "), arg("note:fuel"), arg(""), arg("  "), arg("x")],
        )
        .unwrap();
        assert_eq!(join, "note:fuel, x");
    }
}
