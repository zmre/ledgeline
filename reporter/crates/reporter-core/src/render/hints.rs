//! [`AccountHint`]s from a journal's `account` directives: `better: up|down`,
//! `target: N` and the account's type. Pure: the caller hands in the declarations
//! its pre-flight parse already holds ([`crate::Inputs::account_hints`]).
//!
//! Subaccounts inherit each tag from their nearest ancestor that has it, as
//! hledger inherits account tags. [`RenderContext::hint`] picks the nearest
//! account with any hint, so every hint here already carries the tags it
//! inherits: `fitness ; better: up` and `fitness:run ; target: 40` give
//! `fitness:run` both, and `fitness:run:trail` (no hint of its own) reads
//! `fitness:run`'s.
//!
//! [`RenderContext::hint`]: super::RenderContext::hint

use std::collections::BTreeMap;

use ledgeline_core::Dec;
use ledgeline_core::model::AccountDeclaration;
use ledgeline_core::reports::{ACCOUNT_TYPE_TAG, AccountTypes, parse_account_type_tag};

use super::AccountHint;
use super::options::Better;
use crate::Warning;
use crate::blocks::ValueKind;

/// The hints the `account` directives in `declarations` give, sorted by
/// account, and a warning for each `better:` or `target:` value that can't be
/// read (that tag is ignored). An account declared more than once takes each
/// tag's last value.
#[must_use]
pub fn account_hints<'a>(
    declarations: impl IntoIterator<Item = &'a AccountDeclaration>,
) -> (Vec<AccountHint>, Vec<Warning>) {
    let mut own: BTreeMap<&str, Tags> = BTreeMap::new();
    let mut types = BTreeMap::new();
    let mut warnings = Vec::new();
    for declaration in declarations {
        let account = declaration.name.0.as_str();
        for (key, value) in &declaration.tags {
            let value = value.trim();
            match key.as_str() {
                "better" => match Better::parse(value) {
                    Some(better) => own.entry(account).or_default().0 = Some(better),
                    None => warnings.push(Warning::new(
                        None,
                        format!("account {account}: `better: {value}` is not up or down; ignored"),
                    )),
                },
                "target" => match leading_number(value) {
                    Some(target) => own.entry(account).or_default().1 = Some(target),
                    None => warnings.push(Warning::new(
                        None,
                        format!("account {account}: `target: {value}` is not a number; ignored"),
                    )),
                },
                ACCOUNT_TYPE_TAG => {
                    if let Some(kind) = parse_account_type_tag(value) {
                        types.insert(account.to_string(), kind);
                        // Its parents too: a report cut to a depth shows
                        // them, and their subaccounts may be all that says
                        // what they are.
                        own.entry(account).or_default();
                        for (at, _) in account.match_indices(':') {
                            own.entry(&account[..at]).or_default();
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let types = AccountTypes::from_declared(types);
    let hints = own
        .iter()
        .map(|(&account, &(better, target))| AccountHint {
            account: account.to_string(),
            better: better.or_else(|| inherited(&own, account, |t| t.0)),
            target: target.or_else(|| inherited(&own, account, |t| t.1)),
            kind: types.resolve_group(account),
        })
        .collect();
    (hints, warnings)
}

/// An account's own `better:` and `target:`.
type Tags = (Option<Better>, Option<Dec>);

/// `tag` from `account`'s nearest ancestor that has it.
fn inherited<T>(
    own: &BTreeMap<&str, Tags>,
    account: &str,
    tag: impl Fn(&Tags) -> Option<T>,
) -> Option<T> {
    account
        .match_indices(':')
        .map(|(i, _)| &account[..i])
        .rev()
        .find_map(|parent| own.get(parent).and_then(&tag))
}

/// The number a `target:` starts with, unit text after it ignored
/// (`170 lb`, `40mi`); a number as `goal=` takes it (`.` decimals, an
/// optional `-`).
pub(crate) fn leading_number(text: &str) -> Option<Dec> {
    let end = text
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && c == '-')))
        .map_or(text.len(), |(i, _)| i);
    let number = &text[..end];
    ValueKind::Number
        .check(number)
        .ok()
        .and_then(|()| Dec::parse(number, '.').ok())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ledgeline_core::model::{AccountName, SourcePos};
    use ledgeline_core::reports::AccountType;

    use super::*;
    use crate::render::RenderContext;

    fn declare(name: &str, tags: &[(&str, &str)]) -> AccountDeclaration {
        AccountDeclaration {
            name: AccountName(name.to_string()),
            tags: tags
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            comment: String::new(),
            comment_lines: 0,
            subdirectives: Vec::new(),
            position: SourcePos { line: 1, column: 1 },
            source_file: PathBuf::new(),
            aliases: Vec::new(),
            repeats: Vec::new(),
        }
    }

    #[test]
    fn reads_better_and_target() {
        let accounts = [
            declare("assets:checking", &[("type", "C")]),
            declare(
                "health:weight",
                &[("track", "level"), ("better", "Down"), ("target", "170 lb")],
            ),
            declare("fitness:run", &[("better", "up"), ("target", "40mi")]),
        ];
        let (hints, warnings) = account_hints(&accounts);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            hints,
            [
                AccountHint {
                    account: "assets".to_string(),
                    better: None,
                    target: None,
                    kind: Some(AccountType::Asset),
                },
                AccountHint {
                    account: "assets:checking".to_string(),
                    better: None,
                    target: None,
                    kind: Some(AccountType::Cash),
                },
                AccountHint {
                    account: "fitness:run".to_string(),
                    better: Some(Better::Up),
                    target: Some(Dec::new(40, 0)),
                    kind: None,
                },
                AccountHint {
                    account: "health:weight".to_string(),
                    better: Some(Better::Down),
                    target: Some(Dec::new(170, 0)),
                    kind: None,
                },
            ]
        );
    }

    #[test]
    fn types_come_from_declarations_and_their_groups() {
        let accounts = [
            declare("ausgaben:essen", &[("type", "X")]),
            declare("ausgaben:miete", &[("type", "X"), ("better", "up")]),
            declare("einnahmen", &[("type", "R")]),
        ];
        let ctx = RenderContext {
            hints: account_hints(&accounts).0,
            ..RenderContext::new("lr-test")
        };
        let kind = |account: &str| ctx.hint(account).and_then(|h| h.kind);
        assert_eq!(kind("ausgaben:essen:kantine"), Some(AccountType::Expense));
        assert_eq!(kind("ausgaben"), Some(AccountType::Expense), "a group");
        assert_eq!(kind("einnahmen:lohn"), Some(AccountType::Revenue));
        assert_eq!(kind("sonstiges"), None);
        assert_eq!(
            ctx.hint("ausgaben").and_then(|h| h.better),
            None,
            "a tag goes down the tree, never up"
        );
    }

    #[test]
    fn unreadable_values_warn_and_are_ignored() {
        let accounts = [declare(
            "x",
            &[("better", "sideways"), ("target", "lots"), ("target", "$5")],
        )];
        let (hints, warnings) = account_hints(&accounts);
        assert!(hints.is_empty(), "{hints:?}");
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].message.contains("`better: sideways`"));
        assert_eq!(leading_number("-12.5 kg"), Some(Dec::new(-125, 1)));
        assert_eq!(leading_number("1.2.3"), None);
        assert_eq!(leading_number(""), None);
    }

    #[test]
    fn subaccounts_inherit_each_tag_from_the_nearest_ancestor() {
        let accounts = [
            declare("fitness", &[("better", "up"), ("target", "100")]),
            declare("fitness:run", &[("target", "40")]),
            declare("fitness:swim", &[("better", "down")]),
            // Declared again later: the last value wins.
            declare("fitness:swim", &[("better", "up")]),
        ];
        let (hints, _) = account_hints(&accounts);
        let ctx = RenderContext {
            hints,
            ..RenderContext::new("lr-test")
        };
        let run = ctx.hint("fitness:run:trail").expect("inherited");
        assert_eq!(run.account, "fitness:run");
        assert_eq!(run.better, Some(Better::Up), "from fitness");
        assert_eq!(run.target, Some(Dec::new(40, 0)), "its own");
        let swim = ctx.hint("fitness:swim").expect("its own");
        assert_eq!(swim.better, Some(Better::Up));
        assert_eq!(swim.target, Some(Dec::new(100, 0)), "from fitness");
        assert_eq!(
            ctx.hint("fitness:bike").map(|h| h.account.as_str()),
            Some("fitness")
        );
        assert!(ctx.hint("fitnessx").is_none());
    }
}
