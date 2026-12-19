//! Report depth: `--depth N`, `-N`, `depth:N`, and hledger 2's per-account
//! `--depth REGEX=N` / `depth:REGEX=N`. Checked against hledger 2.0.99 (see
//! `tests::depth_combines_as_hledger_combines_it` and hledger's own
//! `test/balance/depth.test`):
//!
//! - Of several flat `--depth` flags the last wins; of several `depth:N`
//!   query terms the smallest wins; flags and terms together give the
//!   smaller of the two answers, in either order.
//! - A `REGEX=N` rule (case-insensitive, infix) applies to the accounts it
//!   matches and beats the flat depth there. When several match, the most
//!   specific wins: the one that already matches at the shallowest prefix of
//!   the account name is the least specific (`food=2` beats `expenses=3` on
//!   `expenses:food:dining`, since `food` first matches `expenses:food`).
//!   Equally specific rules: the later one wins, which is how a later
//!   `--depth assets=2` overrides an earlier `--depth assets=1`.
//! - `aregister` ignores depth altogether, flags and query terms alike, and
//!   lists the other accounts at full depth (hledger #1448), so its
//!   [`DepthSpec`] is always unlimited.

use regex::{Regex, RegexBuilder};

use super::OptionsError;

/// The largest compiled program one depth regex may build.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// One `REGEX=N` rule.
#[derive(Debug, Clone)]
pub struct DepthRule {
    /// The regex as written.
    pub pattern: String,
    regex: Regex,
    /// The depth for accounts it matches.
    pub depth: usize,
}

impl PartialEq for DepthRule {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern && self.depth == other.depth
    }
}

impl Eq for DepthRule {}

impl DepthRule {
    /// A rule from its regex and depth.
    ///
    /// # Errors
    /// [`OptionsError::Unsupported`] for a regex this engine can't compile.
    pub fn new(pattern: &str, depth: usize) -> Result<Self, OptionsError> {
        let regex = RegexBuilder::new(pattern)
            .case_insensitive(true)
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(|_| {
                OptionsError::Unsupported(format!("the depth regex `{}`", pattern.escape_debug()))
            })?;
        Ok(Self {
            pattern: pattern.to_string(),
            regex,
            depth,
        })
    }

    /// How many leading components of `account` it first matches within, or
    /// `None` when it doesn't match `account` at all.
    fn specificity(&self, account: &str) -> Option<usize> {
        if !self.regex.is_match(account) {
            return None;
        }
        let mut prefix_len = 0;
        for (k, component) in account.split(':').enumerate() {
            prefix_len += component.len() + usize::from(k > 0);
            if self.regex.is_match(&account[..prefix_len]) {
                return Some(k + 1);
            }
        }
        Some(account.split(':').count())
    }
}

/// How deep a report shows accounts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepthSpec {
    /// The depth for every account no rule matches; `None` for all levels.
    /// `Some(0)` folds everything into one row.
    pub flat: Option<usize>,
    /// The per-account rules, in the order given.
    pub rules: Vec<DepthRule>,
}

impl DepthSpec {
    /// Whether it limits nothing.
    #[must_use]
    pub fn is_unlimited(&self) -> bool {
        self.flat.is_none() && self.rules.is_empty()
    }

    /// The depth `account` is shown to, or `None` for all its levels.
    #[must_use]
    pub fn depth_for(&self, account: &str) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None;
        for rule in &self.rules {
            if let Some(specificity) = rule.specificity(account)
                && best.is_none_or(|(s, _)| specificity >= s)
            {
                best = Some((specificity, rule.depth));
            }
        }
        best.map(|(_, depth)| depth).or(self.flat)
    }
}

/// A `--depth`/`depth:` value: `N` or `REGEX=N`.
pub(super) enum DepthValue {
    Flat(usize),
    Rule(DepthRule),
}

pub(super) fn depth_value(value: &str) -> Result<DepthValue, OptionsError> {
    let number = |text: &str| {
        text.parse::<usize>().map_err(|_| {
            OptionsError::Invalid(format!(
                "the depth `{}` is not a number or REGEX=NUMBER",
                value.escape_debug()
            ))
        })
    };
    match value.rsplit_once('=') {
        Some((pattern, n)) if !pattern.is_empty() => {
            Ok(DepthValue::Rule(DepthRule::new(pattern, number(n)?)?))
        }
        _ => number(value).map(DepthValue::Flat),
    }
}
