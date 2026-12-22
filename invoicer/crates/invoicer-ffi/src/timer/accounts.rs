//! The account picker's order (Other… and the pin pickers), as the
//! Invoicer's: with nothing typed, slot 0's account, then the recent slots',
//! then the rest A–Z; typed, Ledgeline's segment-aware match (the web's
//! `matchAccounts`), recent accounts first among equally good matches.
//!
//! The web compares names with `localeCompare`; here they compare without
//! case, then as written, which orders account names the same way.

use std::cmp::Ordering;
use std::collections::BTreeSet;

/// The longest list.
pub(super) const LIMIT: usize = 50;

/// How well a name matches, best first. The tier dominates every other
/// consideration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    /// The query is the account.
    Exact,
    /// The account starts with the query, colons and all.
    FullPrefix,
    /// Query segments prefix consecutive account segments from the root.
    AnchoredHead,
    /// Query segments prefix account segments in order, the last on the
    /// leaf.
    AnchoredLeaf,
    /// Query segments prefix account segments in order, anywhere.
    Ordered,
    /// The leaf contains the query.
    LeafSubstring,
    /// Every query character appears in order, colons aside.
    Subsequence,
}

/// The picker's accounts for `query` over `names` (`recents` and `current`
/// first when nothing is typed), at most [`LIMIT`].
pub(super) fn picker<'a>(
    query: &str,
    names: &[&'a str],
    recents: &[&'a str],
    current: Option<&'a str>,
) -> Vec<&'a str> {
    let typed = query.trim();
    if typed.is_empty() {
        let mut sorted = names.to_vec();
        sorted.sort_by(|a, b| alphabetical(a, b));
        let mut seen = BTreeSet::new();
        return current
            .into_iter()
            .chain(recents.iter().copied())
            .chain(sorted)
            .filter(|name| seen.insert(*name))
            .take(LIMIT)
            .collect();
    }
    let recency = |name: &str| recents.iter().position(|recent| *recent == name);
    let mut matched: Vec<(usize, Tier, &str)> = matches(typed, names)
        .into_iter()
        .enumerate()
        .map(|(at, (tier, name))| (at, tier, name))
        .collect();
    matched.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| match (recency(a.2), recency(b.2)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            })
            .then(a.0.cmp(&b.0))
    });
    matched.into_iter().map(|(_, _, name)| name).collect()
}

/// `names` matching `query`, best first, at most [`LIMIT`]: the tier, then
/// shorter names, then A–Z.
fn matches<'a>(query: &str, names: &[&'a str]) -> Vec<(Tier, &'a str)> {
    let needle = query.trim().to_lowercase();
    let parts: Vec<&str> = needle.split(':').collect();
    let mut matched: Vec<(Tier, &str)> = names
        .iter()
        .filter_map(|name| tier(&needle, &parts, &name.to_lowercase()).map(|tier| (tier, *name)))
        .collect();
    matched.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.chars().count().cmp(&b.1.chars().count()))
            .then_with(|| alphabetical(a.1, b.1))
    });
    matched.truncate(LIMIT);
    matched
}

/// The tier `name` earns for `query` (split at colons into `parts`), both
/// lowercased; `None` for no match.
fn tier(query: &str, parts: &[&str], name: &str) -> Option<Tier> {
    if name == query {
        return Some(Tier::Exact);
    }
    if name.starts_with(query) {
        return Some(Tier::FullPrefix);
    }
    let segments: Vec<&str> = name.split(':').collect();
    if parts.len() <= segments.len()
        && parts
            .iter()
            .zip(&segments)
            .all(|(part, segment)| segment.starts_with(part))
    {
        return Some(Tier::AnchoredHead);
    }
    if let Some(landed) = ordered(parts, &segments) {
        return Some(if landed + 1 == segments.len() {
            Tier::AnchoredLeaf
        } else {
            Tier::Ordered
        });
    }
    // Below here the query is one blob: someone typing `ostc` or `exgro`
    // isn't thinking in segments.
    let flat = query.replace(':', "");
    if segments.last().is_some_and(|leaf| leaf.contains(&flat)) {
        return Some(Tier::LeafSubstring);
    }
    is_subsequence(&flat, &name.replace(':', "")).then_some(Tier::Subsequence)
}

/// Whether `parts` prefix `segments` in order: the segment the last part
/// landed on.
fn ordered(parts: &[&str], segments: &[&str]) -> Option<usize> {
    let mut from = 0;
    let mut landed = None;
    for part in parts {
        let found = from + segments[from..].iter().position(|s| s.starts_with(part))?;
        landed = Some(found);
        from = found + 1;
    }
    landed
}

/// Whether every character of `query` is in `text`, in order.
fn is_subsequence(query: &str, text: &str) -> bool {
    let mut wanted = query.chars().peekable();
    for c in text.chars() {
        if wanted.peek() == Some(&c) {
            wanted.next();
        }
    }
    wanted.peek().is_none()
}

/// A–Z without case, then as written.
fn alphabetical(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "expenses:groceries:costco",
        "expenses:gas",
        "expenses:groceries",
        "clients:acme:advisory",
        "clients:acme:tax-return",
        "clients:globex:audit",
        "internal:admin",
    ];

    #[test]
    fn tiers_rank_as_the_web_does() {
        let parts = |q: &'static str| q.split(':').collect::<Vec<_>>();
        let tier_of = |q: &'static str, name: &str| tier(q, &parts(q), name);
        assert_eq!(tier_of("expenses:gas", "expenses:gas"), Some(Tier::Exact));
        assert_eq!(
            tier_of("expenses:gro", "expenses:groceries:costco"),
            Some(Tier::FullPrefix)
        );
        assert_eq!(
            tier_of("ex:gr", "expenses:groceries:costco"),
            Some(Tier::AnchoredHead)
        );
        assert_eq!(
            tier_of("gr:co", "expenses:groceries:costco"),
            Some(Tier::AnchoredLeaf)
        );
        assert_eq!(
            tier_of("costco", "expenses:groceries:costco"),
            Some(Tier::AnchoredLeaf)
        );
        assert_eq!(
            tier_of("acme", "clients:acme:advisory"),
            Some(Tier::Ordered)
        );
        assert_eq!(
            tier_of("ostc", "expenses:groceries:costco"),
            Some(Tier::LeafSubstring)
        );
        assert_eq!(
            tier_of("exgro", "expenses:groceries"),
            Some(Tier::Subsequence)
        );
        assert_eq!(tier_of("zzz", "expenses:groceries"), None);
    }

    #[test]
    fn typed_best_tier_then_recent_then_shorter() {
        assert_eq!(
            picker("gro", NAMES, &[], None),
            vec!["expenses:groceries", "expenses:groceries:costco"]
        );
        // Equally good: the recent one first.
        assert_eq!(
            picker("acme", NAMES, &["clients:acme:tax-return"], None),
            vec!["clients:acme:tax-return", "clients:acme:advisory"]
        );
        assert_eq!(picker("ADMIN", NAMES, &[], None), vec!["internal:admin"]);
    }

    #[test]
    fn untyped_current_then_recents_then_the_rest_a_to_z() {
        let list = picker(
            "  ",
            NAMES,
            &["internal:admin", "clients:globex:audit"],
            Some("clients:acme:advisory"),
        );
        assert_eq!(
            list,
            vec![
                "clients:acme:advisory",
                "internal:admin",
                "clients:globex:audit",
                "clients:acme:tax-return",
                "expenses:gas",
                "expenses:groceries",
                "expenses:groceries:costco",
            ]
        );
        let many: Vec<String> = (0..80).map(|i| format!("a:{i:02}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(picker("", &many, &[], None).len(), LIMIT);
        assert_eq!(picker("a", &many, &[], None).len(), LIMIT);
    }
}
