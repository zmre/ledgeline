//! The system prompt: short, assembled per session from the
//! host's [`PromptText`]. It says where the assistant is, what it may do at
//! this tier, and the rules. It never preloads the manuals (a local model's
//! context can't hold them); the docs tools fetch what's needed.

use super::config::Tier;
use super::tools::Tool;
use crate::PromptText;
use std::sync::Arc;

/// What the prompt says about the open books, for the read tier and above:
/// the file name, how many transactions over which dates, the commodities and
/// the top-level accounts. No amounts, no payees, no paths. The help tier
/// gets nothing (a hosted help profile must not see the books at all).
pub fn facts(journal: &ledgeline_core::Journal, main_file: Option<&str>) -> String {
    let mut lines = Vec::new();
    if let Some(name) = main_file {
        lines.push(format!("- Main journal file: {name}"));
    }
    let first = journal.transactions.iter().map(|t| t.date.as_str()).min();
    let last = journal.transactions.iter().map(|t| t.date.as_str()).max();
    lines.push(match (first, last) {
        (Some(first), Some(last)) => format!(
            "- {} transactions, {first} to {last}",
            journal.transactions.len()
        ),
        _ => "- No transactions yet".to_string(),
    });
    if let Some(default) = &journal.default_commodity {
        lines.push(format!("- Default commodity: {}", default.0));
    }
    let commodities: Vec<&str> = journal
        .commodity_styles
        .iter()
        .map(|(c, _)| c.0.as_str())
        .filter(|c| !c.is_empty())
        .take(20)
        .collect();
    if !commodities.is_empty() {
        lines.push(format!("- Commodities: {}", commodities.join(", ")));
    }
    let mut tops: Vec<&str> = journal
        .transactions
        .iter()
        .flat_map(|t| t.postings.iter())
        .map(|p| p.account.0.split(':').next().unwrap_or(""))
        .chain(
            journal
                .accounts
                .iter()
                .map(|a| a.name.0.split(':').next().unwrap_or("")),
        )
        .filter(|name| !name.is_empty())
        .collect();
    tops.sort_unstable();
    tops.dedup();
    if !tops.is_empty() {
        lines.push(format!("- Top-level accounts: {}", tops.join(", ")));
    }
    lines.push(format!("- Today: {}", today()));
    lines.join("\n")
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// The system prompt for a session at `tier` with `tools`, plus `facts`
/// about the open books (no amounts). `rounds` is the profile's tool-round
/// limit: at 0 no tools are offered and the prompt says so.
pub fn system(
    text: &PromptText,
    tier: Tier,
    tools: &[Arc<dyn Tool>],
    facts: &str,
    rounds: u32,
) -> String {
    let base = text.base;
    if rounds == 0 {
        let facts = if facts.trim().is_empty() {
            String::new()
        } else {
            format!("\n\nAbout these books:\n{}", facts.trim())
        };
        return format!(
            "{base}\n\nTools are unavailable: this assistant profile allows no \
             tool calls, so you can't search the manuals or read the books. \
             Answer from your own knowledge and what the user tells you, say \
             when you aren't sure, and never state the user's balances or \
             amounts unless they gave them to you.{facts}"
        );
    }
    let tools_line = if tools.is_empty() {
        "\n\nYou have no tools in this conversation; answer from what the user tells you."
            .to_string()
    } else {
        format!(
            "\n\nTools: {}.",
            tools
                .iter()
                .map(|tool| tool.name())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let facts = if facts.trim().is_empty() {
        String::new()
    } else {
        format!("\n\nAbout these books:\n{}", facts.trim())
    };
    let guidance = if tools.is_empty() {
        ""
    } else {
        (text.guidance)(tier)
    };
    // A build that can't run hledger (the iOS app) offers no `hledger_usage`,
    // and an `hledger` tool with only the reports core computes; the
    // guidance above still names the manual and the tool.
    let no_hledger = if tools.is_empty() || tools.iter().any(|tool| tool.name() == "hledger_usage")
    {
        ""
    } else {
        text.no_hledger
    };
    format!(
        "{base}{}{tools_line}{guidance}{no_hledger}{facts}",
        (text.tier)(tier)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEXT: PromptText = PromptText {
        version: 1,
        app: "App",
        docs: "app",
        base: "BASE",
        tier: |_| "\n\nTIER",
        guidance: |_| "\n\nGUIDE",
        no_hledger: "\n\nNO-HLEDGER",
    };

    #[test]
    fn the_parts_come_in_order() {
        assert_eq!(
            system(&TEXT, Tier::Read, &[], "- x", 10),
            "BASE\n\nTIER\n\nYou have no tools in this conversation; answer from what the user tells you.\n\nAbout these books:\n- x"
        );
        assert!(system(&TEXT, Tier::Read, &[], "", 0).starts_with("BASE\n\nTools are unavailable"));
    }

    #[test]
    fn facts_say_no_amounts() {
        let journal = ledgeline_core::parse_journal(
            "2026-01-02 Shop\n    expenses:food  $5\n    assets:cash\n",
            "",
        )
        .expect("parses");
        let facts = facts(&journal, Some("main.journal"));
        assert!(
            facts.contains("- Main journal file: main.journal"),
            "{facts}"
        );
        assert!(
            facts.contains("1 transactions, 2026-01-02 to 2026-01-02"),
            "{facts}"
        );
        assert!(
            facts.contains("Top-level accounts: assets, expenses"),
            "{facts}"
        );
    }
}
