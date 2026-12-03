//! The `/api/budget/{lines,file,reference,gaps}` HTTP surface — the budget
//! editor, plus the read-only gaps section the bars sit above.
//!
//! Everything here is hermetic: no subprocess, no network, a scratch journal per
//! test.
//!
//! The properties this file exists to pin, in order of how much a regression
//! would cost:
//!
//! 1. **An isolated edit changes one number and nothing else.** Asserted on the
//!    bytes, over a journal deliberately full of things that must not move: a
//!    column-aligned rule, a comment, a second rule, real transactions. A
//!    rewrite that reformats a journal is unrecoverable damage to the most
//!    valuable file this application touches.
//! 2. **A rule stays balanced.** Editing a goal in an explicitly-balanced rule
//!    moves its counter-leg by exactly the delta; an ambiguous one is refused
//!    rather than guessed at.
//! 3. **Income signs round-trip.** A user types `1200` for an income goal, the
//!    journal says `$-1200`, and reading it back offers `1200` again.
//! 4. **A stale revision is a 409**, and nothing is written.
//! 5. **Creating `budget.journal` never overwrites anything**, and writes the
//!    new file before the `include` that names it.
//! 6. **The token guard covers all five routes.**
//! 7. **No response body contains an absolute path.**

mod common;

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AccessToken, AppState, Security, router_with_security, router_with_state};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// The scratch tree
// ---------------------------------------------------------------------------

/// A journal whose every byte is a hostage.
///
/// The alignment, the header comment, the second rule and the transactions are
/// all here so that "only the number I edited changed" is a claim with something
/// to be false about.
const JOURNAL: &str = "\
; household books
;
; The budget lives at the top, the ledger below it.

~ monthly  household budget
    (expenses:food)      $400
    (expenses:bus)        $20

~ yearly  annual budget
    (income:interest)  $-1200

2026-01-05 grocery
    expenses:food     $352.10
    assets:checking

2026-01-12 bus pass
    expenses:bus       $23.00
    assets:checking
";

struct Tree {
    dir: TempDir,
    state: AppState,
}

impl Tree {
    fn with(text: &str) -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), text).expect("write journal");
        let state = AppState::from_journal_path(dir.path().join("main.journal"))
            .expect("the scratch journal opens");
        Self { dir, state }
    }

    fn budgeted() -> Self {
        Self::with(JOURNAL)
    }

    fn router(&self) -> axum::Router {
        router_with_state(self.state.clone())
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(relative)).expect("read back")
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    /// Every file in the tree, keyed by its relative path.
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        walk(self.dir.path(), self.dir.path(), &mut files);
        files
    }
}

fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, into);
        } else if let Ok(bytes) = std::fs::read(&path)
            && let Ok(relative) = path.strip_prefix(root)
        {
            into.insert(relative.to_string_lossy().into_owned(), bytes);
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

async fn send(router: axum::Router, request: Request<Body>) -> (StatusCode, String) {
    let response = router.oneshot(request).await.expect("router responds");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body collects")
        .to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn json_or_text(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_string()))
}

async fn get(tree: &Tree, uri: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let (status, body) = send(tree.router(), request).await;
    (status, json_or_text(&body))
}

async fn send_json(tree: &Tree, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

/// The `main.journal` entry of a `GET /api/budget/lines` body.
fn main_file(body: &Value) -> &Value {
    body["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .find(|file| file["journalId"] == json!("main.journal"))
        .expect("main.journal is listed")
}

/// The current revision of `main.journal`.
async fn revision(tree: &Tree) -> String {
    let (status, body) = get(tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    main_file(&body)["revision"]
        .as_str()
        .expect("a revision")
        .to_string()
}

/// A `set` change against the current revision.
async fn set(tree: &Tree, index: usize, mantissa: &str, places: u32) -> (StatusCode, Value) {
    let revision = revision(tree).await;
    send_json(
        tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": revision,
            "change": {"kind": "set", "index": index,
                       "value": {"mantissa": mantissa, "places": places}}
        }),
    )
    .await
}

// ===========================================================================
// Reading
// ===========================================================================

/// Every goal, grouped by rule, with the amount as the file writes it AND the
/// magnitude the user is meant to type.
#[tokio::test]
async fn the_listing_reports_rules_goals_and_both_signs() {
    let tree = Tree::budgeted();
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["editable"], json!(true));
    assert_eq!(body["defaultTarget"], json!("main.journal"));
    // The journal already has rules, so there is nothing to create.
    assert_eq!(body["canCreateFile"], json!(false));

    let file = main_file(&body);
    assert_eq!(file["writable"], json!(true));
    let rules = file["rules"].as_array().expect("rules is an array");
    assert_eq!(rules.len(), 2);

    // A bare interval reports both readings, and they agree.
    assert_eq!(
        rules[0]["period"],
        json!({"raw": "monthly", "simple": "monthly"})
    );
    assert_eq!(rules[0]["description"], json!("household budget"));
    assert_eq!(rules[0]["line"], json!(5));
    let food = &rules[0]["lines"][0];
    assert_eq!(food["account"], json!("expenses:food"));
    assert_eq!(food["index"], json!(0));
    assert_eq!(food["unbalanced"], json!(true));
    assert_eq!(food["inverted"], json!(false));
    assert_eq!(food["entry"]["commodity"], json!("$"));
    assert_eq!(food["entry"]["value"]["mantissa"], json!("400"));
    assert!(food["locked"].is_null(), "an ordinary goal is editable");

    // The income goal is the sign case: `$-1200` in the file, `1200` in the box.
    let interest = &rules[1]["lines"][0];
    assert_eq!(interest["account"], json!("income:interest"));
    assert_eq!(interest["inverted"], json!(true));
    assert_eq!(interest["entry"]["value"]["mantissa"], json!("1200"));
    assert_eq!(interest["amount"]["$"]["mantissa"], json!("-1200"));
}

/// A goal on a declared `type: G` account is inverted, because a gain IS a
/// revenue — the same fold `budget_gaps` files it under.
///
/// The two used to disagree: the gaps section put a gain in Revenue while
/// `inverted_with` asked `resolve_account_type == Some(Revenue)`, which no
/// subtype satisfies, so the editor showed and wrote the goal with the opposite
/// sign to the section it was listed in. `seed_scenario` then read that goal
/// straight into a projection line (plan 22, amendment 42).
///
/// The account is named so NO English heuristic can classify it: only the
/// declaration can make this revenue.
#[tokio::test]
async fn a_gain_typed_goal_is_inverted_like_any_other_revenue() {
    let tree = Tree::with(
        "\
account plusvalia:acciones  ; type: G

~ yearly  annual budget
    (plusvalia:acciones)  $-5000
",
    );
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let goal = &main_file(&body)["rules"][0]["lines"][0];
    assert_eq!(goal["account"], json!("plusvalia:acciones"));
    assert_eq!(
        goal["inverted"],
        json!(true),
        "a `type: G` goal is revenue, so the editor must offer it as a magnitude"
    );
    assert_eq!(goal["entry"]["value"]["mantissa"], json!("5000"));
    assert_eq!(goal["amount"]["$"]["mantissa"], json!("-5000"));
}

/// A rule whose period is more than a bare interval is LISTED, with its header's
/// own words and a `simple` of null.
///
/// Before the period grammar, a journal holding any of these would not open at
/// all — the parse failed on the header and took the whole ledger with it. That
/// it now appears here, read-only and with a sentence, is the change. The two
/// fields are asserted separately because they are the two different questions a
/// client asks: what does the header say, and can I offer it.
#[tokio::test]
async fn a_rule_the_editor_cannot_offer_is_listed_with_its_raw_period() {
    let tree = Tree::with(
        "~ every 2 weeks  paycheck\n    (income:salary)  $-2000\n\
         \n~ monthly from 2027  future rent\n    (expenses:rent)  $1500\n\
         \n~ every last day of month  commute\n    (expenses:bus)  $5\n\
         \n~ monthly  household budget\n    (expenses:food)  $400\n",
    );
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let rules = main_file(&body)["rules"]
        .as_array()
        .expect("rules is an array")
        .clone();
    assert_eq!(rules.len(), 4, "every rule is listed, none is dropped");

    // Understood, but says more than a bare interval: no `simple`, and locked.
    for (at, raw) in [(0, "every 2 weeks"), (1, "monthly from 2027")] {
        assert_eq!(rules[at]["period"]["raw"], json!(raw));
        assert!(
            rules[at]["period"]["simple"].is_null(),
            "{raw} is not a period the editor offers"
        );
        assert!(!rules[at]["locked"].is_null(), "{raw} is read-only");
    }
    // Not understood at all: the lock says so in different words, because the
    // consequence differs — this rule contributes no goals to the bars either.
    assert_eq!(rules[2]["period"]["raw"], json!("every last day of month"));
    assert!(rules[2]["period"]["simple"].is_null());
    assert!(
        rules[2]["locked"]
            .as_str()
            .is_some_and(|why| why.contains("contributes no goals")),
        "an unenumerable period says so: {}",
        rules[2]["locked"]
    );
    // And the ordinary rule alongside them is untouched and still editable.
    assert_eq!(
        rules[3]["period"],
        json!({"raw": "monthly", "simple": "monthly"})
    );
    assert!(rules[3]["locked"].is_null());
    assert!(rules[3]["lines"][0]["locked"].is_null());
}

/// The history strip: subaccount-inclusive, oldest first, with the running
/// period flagged rather than silently shown as a whole one.
#[tokio::test]
async fn the_reference_strip_reports_recent_actuals() {
    let tree = Tree::with(
        "~ monthly  b\n    (expenses:food)  $400\n\n\
         2026-01-05 a\n    expenses:food          $100.00\n    assets:checking\n\n\
         2026-01-20 b\n    expenses:food:dining    $25.00\n    assets:checking\n\n\
         2026-02-04 c\n    expenses:food           $60.00\n    assets:checking\n",
    );
    let (status, body) = get(
        &tree,
        "/api/budget/reference?account=expenses:food&interval=monthly&count=2&asOf=2026-02-15",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["account"], json!("expenses:food"));
    assert_eq!(body["inverted"], json!(false));

    let periods = body["periods"].as_array().expect("periods");
    assert_eq!(periods.len(), 2);
    assert_eq!(periods[0]["key"], json!("2026-01"));
    assert_eq!(periods[0]["complete"], json!(true));
    // $100 + $25 of dining: the subaccount is included, which is what makes the
    // figure comparable to the goal it sits beside.
    assert_eq!(periods[0]["total"]["$"]["mantissa"], json!("12500"));
    assert_eq!(periods[1]["key"], json!("2026-02"));
    assert_eq!(periods[1]["complete"], json!(false));
    assert_eq!(periods[1]["end"], json!("2026-02-15"));

    // The average is the figure a budget is set from, so it covers the COMPLETE
    // periods only — January's $125, not January-and-a-bit-of-February.
    assert_eq!(body["averagedPeriods"], json!(1));
    assert_eq!(body["average"]["$"]["mantissa"], json!("12500"));
}

/// The average excludes the running period, and says how many it covers so the
/// UI can label it — and can tell "no complete periods" from "an average of nil".
#[tokio::test]
async fn the_reference_average_covers_only_whole_periods() {
    let tree = Tree::with(
        "~ monthly  b\n    (expenses:food)  $400\n\n\
         2026-01-10 a\n    expenses:food   $100.00\n    assets:checking\n\n\
         2026-02-10 b\n    expenses:food   $200.00\n    assets:checking\n\n\
         2026-03-02 c\n    expenses:food   $900.00\n    assets:checking\n",
    );
    let (status, body) = get(
        &tree,
        "/api/budget/reference?account=expenses:food&interval=monthly&count=3&asOf=2026-03-15",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // ($100 + $200) / 2 = $150 — March's $900 is a half-month and is left out,
    // or the mean would swing with the calendar rather than with spending.
    assert_eq!(body["averagedPeriods"], json!(2));
    assert_eq!(body["average"]["$"]["mantissa"], json!("15000"));

    // With nothing complete there is no average at all, reported as a count of
    // zero rather than as a confident $0.00.
    let (status, body) = get(
        &tree,
        "/api/budget/reference?account=expenses:food&interval=yearly&count=1&asOf=2026-03-15",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["averagedPeriods"], json!(0));
    assert_eq!(body["average"], json!({}));
}

/// An income account's average is oriented the same way its periods are, so the
/// strip cannot show a positive month beside a negative mean.
#[tokio::test]
async fn the_reference_average_is_oriented_like_its_periods() {
    let tree = Tree::with(
        "~ yearly  b\n    (income:interest)  $-1200\n\n\
         2026-01-31 d\n    assets:checking   $80.00\n    income:interest\n\n\
         2026-02-28 d\n    assets:checking  $120.00\n    income:interest\n",
    );
    let (status, body) = get(
        &tree,
        // 2026-02-28 IS February's last day, so both buckets are complete and
        // both count toward the mean.
        "/api/budget/reference?account=income:interest&interval=monthly&count=2&asOf=2026-02-28",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["inverted"], json!(true));
    // The journal holds $-80 and $-120; the strip shows 80 and 120, and the mean
    // shows 100 — not -100.
    assert_eq!(body["periods"][0]["total"]["$"]["mantissa"], json!("8000"));
    assert_eq!(body["average"]["$"]["mantissa"], json!("10000"));
    assert_eq!(body["averagedPeriods"], json!(2));
}

/// Income reads back the way it is typed here too, so the strip and the box
/// agree about which way round the numbers go.
#[tokio::test]
async fn the_reference_strip_orients_income_like_the_goal_box() {
    let tree = Tree::with(
        "~ yearly  b\n    (income:interest)  $-1200\n\n\
         2026-03-31 dividend\n    assets:checking   $80.00\n    income:interest\n",
    );
    let (status, body) = get(
        &tree,
        "/api/budget/reference?account=income:interest&interval=yearly&count=1&asOf=2026-12-31",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["inverted"], json!(true));
    // The journal says `$-80`; the strip says `80`, like the box does.
    assert_eq!(body["periods"][0]["total"]["$"]["mantissa"], json!("8000"));
}

// ===========================================================================
// Writing
// ===========================================================================

/// The headline property: one number moves, every other byte is where it was.
#[tokio::test]
async fn setting_a_goal_changes_one_number_and_nothing_else() {
    let tree = Tree::budgeted();
    let (status, body) = set(&tree, 0, "45000", 2).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let after = tree.read("main.journal");
    assert_eq!(after, JOURNAL.replace("$400", "$450.00"));
    // Said plainly as well as by equality: the alignment, the comment block, the
    // second rule and both transactions are untouched.
    assert!(after.contains("    (expenses:bus)        $20\n"));
    assert!(after.contains("; The budget lives at the top, the ledger below it.\n"));
    assert!(after.contains("    expenses:food     $352.10\n"));

    // The response describes the file that now exists, so the next save needs no
    // extra round trip.
    let food = &body["rules"][0]["lines"][0];
    assert_eq!(food["entry"]["value"]["mantissa"], json!("45000"));
    assert_eq!(food["entry"]["value"]["places"], json!(2));
}

/// An income goal typed as a magnitude lands negative, and reads back as the
/// magnitude again — the round trip the whole sign rule exists for.
#[tokio::test]
async fn an_income_goal_round_trips_through_its_magnitude() {
    let tree = Tree::budgeted();
    // Index 2 is `income:interest` — the third goal line in the file.
    let (status, body) = set(&tree, 2, "1500", 0).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        tree.read("main.journal")
            .contains("    (income:interest)  $-1500\n"),
        "{}",
        tree.read("main.journal")
    );

    let (status, body2) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body2}");
    let interest = &main_file(&body2)["rules"][1]["lines"][0];
    assert_eq!(interest["entry"]["value"]["mantissa"], json!("1500"));
    assert_eq!(interest["amount"]["$"]["mantissa"], json!("-1500"));
    let _ = body;
}

/// A rule whose amounts are all written down has its counter-leg moved by
/// exactly the delta, so the rule still balances — which the parser then
/// enforces on the way back in.
#[tokio::test]
async fn editing_an_explicitly_balanced_rule_moves_its_counter_leg() {
    let tree = Tree::with(
        "~ monthly  budget\n\
         \x20   expenses:food      $400\n\
         \x20   expenses:rent     $1500\n\
         \x20   assets:checking  $-1900\n",
    );
    let (status, body) = set(&tree, 0, "450", 0).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(after.contains("    expenses:food      $450\n"), "{after}");
    assert!(after.contains("    expenses:rent     $1500\n"), "{after}");
    assert!(after.contains("    assets:checking  $-1950\n"), "{after}");
}

/// Editing the funding leg of a three-way rule is genuinely ambiguous — nothing
/// in the file says whether food or rent absorbs it — so it is refused with a
/// sentence, and nothing is written.
#[tokio::test]
async fn an_ambiguous_counter_leg_is_refused_and_writes_nothing() {
    let tree = Tree::with(
        "~ monthly  budget\n\
         \x20   expenses:food      $400\n\
         \x20   expenses:rent     $1500\n\
         \x20   assets:checking  $-1900\n",
    );
    let before = tree.snapshot();
    let (status, body) = set(&tree, 2, "-2000", 0).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("unbalanced"),
        "the refusal must say why: {body}"
    );
    assert_eq!(tree.snapshot(), before, "nothing may be written");
}

/// A goal added to an existing rule lands in that rule, right-aligned onto its
/// amount column, and touches nothing else.
#[tokio::test]
async fn adding_a_goal_appends_to_the_named_rule() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": revision,
            "change": {"kind": "add", "block": 0, "account": "expenses:shopping",
                       "value": {"mantissa": "250", "places": 0}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(
        after.contains("    (expenses:bus)        $20\n    (expenses:shopping)  $250\n"),
        "{after}"
    );
    assert!(after.contains("~ yearly  annual budget\n"), "{after}");
}

/// A new rule is appended at the end of the file, in the `(account)` idiom, and
/// the original text is still a prefix of the result.
#[tokio::test]
async fn adding_a_rule_appends_it_at_the_end() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": revision,
            "change": {"kind": "addRule", "period": "weekly", "description": "weekly spending",
                       "account": "expenses:coffee",
                       "value": {"mantissa": "1500", "places": 2}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(
        after.starts_with(JOURNAL),
        "an append rewrote earlier bytes"
    );
    assert!(
        after.ends_with("~ weekly  weekly spending\n    (expenses:coffee)  $15.00\n"),
        "{after}"
    );
}

/// Two goals added in a row share ONE rule.
///
/// The bug this pins: every `addRule` opened a block of its own, so a journal
/// edited from the tab grew a `~ monthly  monthly budget` header per goal —
///
/// ```journal
/// ~ monthly  monthly budget
///     (expenses:whatever)    $5
///
/// ~ monthly  monthly budget
///     (expenses:other)    $10
/// ```
///
/// The first goal opens the rule (nothing states that recurrence under that name
/// yet); the second joins it. `docs/budget.md`: "adding a goal puts it in the
/// existing rule of that period, creating one only if there is none".
#[tokio::test]
async fn two_added_goals_share_one_rule() {
    let tree = Tree::budgeted();
    for (account, mantissa) in [("expenses:whatever", "500"), ("expenses:other", "1000")] {
        let revision = revision(&tree).await;
        let (status, body) = send_json(
            &tree,
            "PUT",
            "/api/budget/lines/main.journal",
            json!({
                "revision": revision,
                "change": {"kind": "addRule", "period": "monthly",
                           "description": "monthly budget", "account": account,
                           "value": {"mantissa": mantissa, "places": 2}}
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let after = tree.read("main.journal");
    assert_eq!(
        after.matches("~ monthly  monthly budget").count(),
        1,
        "the second goal opened a second rule\n{after}"
    );
    assert!(
        after.ends_with(concat!(
            "~ monthly  monthly budget\n",
            "    (expenses:whatever)  $5.00\n",
            "    (expenses:other)    $10.00\n",
        )),
        "{after}"
    );
    // And the rest of the file is exactly as it was: the rule that was already
    // there, its alignment, its comments and the ledger below it.
    assert!(after.starts_with(JOURNAL), "{after}");

    // The same fact read back through the listing: three rules, and the one that
    // was created holds both goals.
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rules = main_file(&body)["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 3, "{body}");
    let added = rules
        .iter()
        .find(|rule| rule["description"] == json!("monthly budget"))
        .expect("the created rule");
    let lines = added["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 2, "{added}");
    assert_eq!(lines[0]["account"], json!("expenses:whatever"));
    assert_eq!(lines[1]["account"], json!("expenses:other"));
}

/// A goal for an account the joined rule already budgets is refused — as the
/// caller's mistake, with a sentence, and without writing anything.
///
/// Worth an endpoint test rather than only a unit one because the STATUS is the
/// point: this is reachable by clicking "Add a budget goal" and picking a
/// category that is already budgeted, and a `500` would tell the user their
/// journal engine is broken when the answer is "edit the goal you have".
#[tokio::test]
async fn a_second_goal_for_a_budgeted_account_is_refused() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let before = tree.snapshot();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": revision,
            "change": {"kind": "addRule", "period": "monthly",
                       "description": "household budget", "account": "expenses:food",
                       "value": {"mantissa": "500", "places": 0}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("expenses:food"),
        "the refusal must name the goal to change instead: {body}"
    );
    assert_eq!(tree.snapshot(), before, "nothing may be written");
}

/// Removing a rule's only goal removes the rule; removing one of several removes
/// just its line.
#[tokio::test]
async fn removing_a_goal_removes_it() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": revision, "change": {"kind": "remove", "index": 1}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(!after.contains("expenses:bus)"), "{after}");
    assert!(after.contains("    (expenses:food)      $400\n"), "{after}");
    assert!(after.contains("~ yearly  annual budget\n"), "{after}");
}

/// Plan 54: changing a goal's period moves it out of its rule and into one of
/// the new period, with the same name, in one write.
#[tokio::test]
async fn moving_a_goal_changes_its_period_in_one_write() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": revision, "change": {"kind": "move", "index": 1, "period": "yearly",
                                                "value": {"mantissa": "240", "places": 0}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(!after.contains("(expenses:bus)        $20"), "{after}");
    assert!(
        after.ends_with("\n~ yearly  household budget\n    (expenses:bus)  $240\n"),
        "{after}"
    );
    // The response describes the file as written, so the next save is not stale.
    let periods: Vec<&str> = body["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .filter_map(|rule| rule["period"]["simple"].as_str())
        .collect();
    assert_eq!(periods, ["monthly", "yearly", "yearly"], "{body}");
}

/// The magnitude crosses the boundary signed like any other income goal.
#[tokio::test]
async fn moving_an_income_goal_keeps_its_sign_convention() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": revision, "change": {"kind": "move", "index": 2, "period": "monthly",
                                                "value": {"mantissa": "100", "places": 0}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = tree.read("main.journal");
    assert!(
        !after.contains("~ yearly"),
        "the emptied rule goes: {after}"
    );
    assert!(
        after.ends_with("\n~ monthly  annual budget\n    (income:interest)  $-100\n"),
        "{after}"
    );
}

/// A goal that is one of its rule's balancing postings keeps its period.
#[tokio::test]
async fn moving_a_balancing_posting_is_refused_and_writes_nothing() {
    let tree = Tree::with(
        "~ monthly  budget\n\
         \x20   expenses:food     $400\n\
         \x20   assets:checking  $-400\n",
    );
    let revision = revision(&tree).await;
    let before = tree.snapshot();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": revision, "change": {"kind": "move", "index": 0, "period": "yearly",
                                                "value": {"mantissa": "4800", "places": 0}}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.to_string().contains("cannot be changed here"),
        "{body}"
    );
    assert_eq!(tree.snapshot(), before, "nothing may be written");
}

/// A move quoting an old revision is a conflict, like every other change.
#[tokio::test]
async fn a_stale_move_is_a_conflict() {
    let tree = Tree::budgeted();
    let before = tree.snapshot();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": "stale", "change": {"kind": "move", "index": 1, "period": "yearly",
                                                "value": {"mantissa": "240", "places": 0}}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.snapshot(), before);
}

/// A period Ledgeline does not model is refused before anything is written,
/// rather than producing a rule whose recurrence it cannot state.
#[tokio::test]
async fn an_unmodelled_period_is_refused() {
    let tree = Tree::budgeted();
    let revision = revision(&tree).await;
    let before = tree.snapshot();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": revision,
            "change": {"kind": "addRule", "period": "fortnightly", "description": "",
                       "account": "expenses:coffee",
                       "value": {"mantissa": "15", "places": 0}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(tree.snapshot(), before);
}

/// A revision from before somebody else's write is a 409, and nothing is
/// written — the check that keeps two editors from clobbering each other.
#[tokio::test]
async fn a_stale_revision_is_a_conflict() {
    let tree = Tree::budgeted();
    let stale = revision(&tree).await;
    // Somebody else edits the file.
    std::fs::write(tree.path("main.journal"), JOURNAL.replace("$20", "$25")).expect("write");
    let before = tree.snapshot();

    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({
            "revision": stale,
            "change": {"kind": "set", "index": 0, "value": {"mantissa": "450", "places": 0}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.snapshot(), before, "nothing may be written");
}

/// Setting a goal to the number it already holds writes NOTHING — a
/// byte-identical write still bumps mtime, and a user's own watch loop would see
/// a change that did not happen.
#[tokio::test]
async fn a_no_op_save_does_not_touch_the_file() {
    let tree = Tree::budgeted();
    let before = std::fs::metadata(tree.path("main.journal"))
        .and_then(|meta| meta.modified())
        .expect("mtime");
    let (status, body) = set(&tree, 0, "400", 0).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(tree.read("main.journal"), JOURNAL);
    let after = std::fs::metadata(tree.path("main.journal"))
        .and_then(|meta| meta.modified())
        .expect("mtime");
    assert_eq!(before, after, "a no-op must not rewrite the file");
}

/// A handle naming a file the parse never read is a 404 that quotes only what
/// the caller sent.
#[tokio::test]
async fn an_unknown_journal_is_a_not_found() {
    let tree = Tree::budgeted();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/nope.journal",
        json!({
            "revision": "x",
            "change": {"kind": "set", "index": 0, "value": {"mantissa": "1", "places": 0}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// A traversal handle is refused on SYNTAX, before any filesystem call, so the
/// route is never an existence oracle.
#[tokio::test]
async fn a_traversal_handle_is_refused_on_shape() {
    let tree = Tree::budgeted();
    for id in ["../outside.journal", "/etc/passwd", "a/../../b.journal"] {
        let (status, body) = send_json(
            &tree,
            "PUT",
            &format!("/api/budget/lines/{id}"),
            json!({
                "revision": "x",
                "change": {"kind": "set", "index": 0, "value": {"mantissa": "1", "places": 0}}
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}: {body}");
    }
}

// ===========================================================================
// Creating a budget file
// ===========================================================================

/// The first-goal path: create `budget.journal`, and `include` it from the main
/// journal at EOF.
#[tokio::test]
async fn creating_a_budget_file_writes_it_and_includes_it() {
    let tree = Tree::with("2026-01-05 grocery\n    expenses:food   $10.00\n    assets:checking\n");
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["canCreateFile"], json!(true));
    assert_eq!(body["createFileName"], json!("budget.journal"));
    // With no rules and no transaction-free file, the root is the fallback home:
    // a goal has to be able to go somewhere even before the button is pressed.
    assert_eq!(body["defaultTarget"], json!("main.journal"));
    assert!(
        main_file(&body)["rules"]
            .as_array()
            .expect("rules")
            .is_empty()
    );

    let (status, body) = send_json(&tree, "POST", "/api/budget/file", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journalId"], json!("budget.journal"));
    assert_eq!(body["includedAs"], json!("include budget.journal"));
    assert_eq!(body["mainJournalId"], json!("main.journal"));

    assert!(tree.read("budget.journal").starts_with("; Budget goals."));
    let main = tree.read("main.journal");
    assert!(main.ends_with("include budget.journal\n"), "{main}");
    assert!(main.starts_with("2026-01-05 grocery\n"), "{main}");

    // The new file is now the default home, and the button is gone.
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["canCreateFile"], json!(false));
    assert_eq!(body["defaultTarget"], json!("budget.journal"));
    // main.journal holds transactions, so it is no longer offered as a home.
    let ids: Vec<&str> = body["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(|file| file["journalId"].as_str())
        .collect();
    assert_eq!(ids, ["budget.journal"]);
}

/// A goal can be added to the file that was just created, which is the whole
/// point of creating it.
#[tokio::test]
async fn a_created_budget_file_accepts_the_first_goal() {
    let tree = Tree::with("2026-01-05 grocery\n    expenses:food   $10.00\n    assets:checking\n");
    let (status, body) = send_json(&tree, "POST", "/api/budget/file", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, listing) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{listing}");
    let revision = listing["files"][0]["revision"]
        .as_str()
        .expect("a revision")
        .to_string();
    let (status, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/budget.journal",
        json!({
            "revision": revision,
            "change": {"kind": "addRule", "period": "monthly", "description": "monthly budget",
                       "account": "expenses:food",
                       "value": {"mantissa": "40000", "places": 2}}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        tree.read("budget.journal")
            .ends_with("~ monthly  monthly budget\n    (expenses:food)  $400.00\n"),
        "{}",
        tree.read("budget.journal")
    );
}

/// An existing `budget.journal` is NEVER written over, even though the journal
/// has no rules and the file is not included.
#[tokio::test]
async fn an_existing_budget_file_is_never_overwritten() {
    let tree = Tree::with("2026-01-05 grocery\n    expenses:food   $10.00\n    assets:checking\n");
    std::fs::write(tree.path("budget.journal"), "; someone else's notes\n").expect("write");
    let before = tree.snapshot();

    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["canCreateFile"],
        json!(false),
        "the button must not be offered when it would fail"
    );

    let (status, body) = send_json(&tree, "POST", "/api/budget/file", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.snapshot(), before, "nothing may be written");
}

/// A journal that already has rules is not given a second home for them.
#[tokio::test]
async fn a_journal_with_rules_is_not_given_another_budget_file() {
    let tree = Tree::budgeted();
    let before = tree.snapshot();
    let (status, body) = send_json(&tree, "POST", "/api/budget/file", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.snapshot(), before);
}

// ===========================================================================
// The gaps section
// ===========================================================================

/// A journal that budgets ONE of its three categories, so the gaps route has
/// something to find and something to leave out.
const GAPS_JOURNAL: &str = "\
~ monthly  household budget
    (expenses:food)      $400

2026-01-05 grocery
    expenses:food       $352.10
    assets:checking

2026-01-09 car insurance
    expenses:insurance  $140.00
    assets:checking

2026-01-25 consulting
    assets:checking     $900.00
    income:consulting  $-900.00
";

/// The body: the two sections, the span they cover, and — the point of the
/// whole thing — the budgeted category and the funding leg both absent.
#[tokio::test]
async fn the_gaps_route_reports_what_the_budget_does_not_cover() {
    let tree = Tree::with(GAPS_JOURNAL);
    let (status, body) = get(
        &tree,
        "/api/budget/gaps?end=2026-01-31&interval=monthly&count=1&depth=2",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Echoed so the section cannot be labelled with a range it does not cover.
    assert_eq!(body["from"], json!("2026-01-01"));
    assert_eq!(body["to"], json!("2026-01-31"));

    let revenue = body["revenue"].as_array().expect("revenue is an array");
    assert_eq!(revenue.len(), 1);
    assert_eq!(revenue[0]["account"], json!("income:consulting"));
    assert_eq!(revenue[0]["depth"], json!(2));
    // Credit-normal, exactly as the journal writes it — the UI flips it, not us.
    assert_eq!(revenue[0]["total"]["$"]["mantissa"], json!("-90000"));

    let expense = body["expense"].as_array().expect("expense is an array");
    assert_eq!(expense.len(), 1);
    assert_eq!(expense[0]["account"], json!("expenses:insurance"));
    assert_eq!(expense[0]["total"]["$"]["mantissa"], json!("14000"));

    // `expenses:food` has a goal, so it is covered; `assets:checking` funds all
    // three transactions and is not spending at all. Neither is a gap.
    let listed: Vec<&str> = revenue
        .iter()
        .chain(expense.iter())
        .filter_map(|row| row["account"].as_str())
        .collect();
    assert!(!listed.contains(&"expenses:food"), "{listed:?}");
    assert!(!listed.contains(&"assets:checking"), "{listed:?}");
}

/// The window params go through the same validator the bars' do, so a typo is
/// a 400 rather than a silently different span.
#[tokio::test]
async fn the_gaps_route_refuses_an_unknown_interval() {
    let tree = Tree::with(GAPS_JOURNAL);
    let (status, body) = get(
        &tree,
        "/api/budget/gaps?end=2026-01-31&interval=fortnightly&count=1",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

// ===========================================================================
// Access control and disclosure
// ===========================================================================

/// All five routes sit above the token guard. Two of them write to the user's
/// journal directory, so this is the test that fails rather than shipping if
/// anyone moves them below it.
#[tokio::test]
async fn every_budget_route_requires_the_token() {
    const PORT: u16 = 5098;
    const HOST: &str = "127.0.0.1:5098";
    let tree = Tree::budgeted();
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");

    let probe = |method: &'static str, uri: &'static str, auth: Option<&'static str>| {
        let state = tree.state.clone();
        let security = Security::local(token.clone(), PORT);
        async move {
            let mut builder = Request::builder()
                .method(method)
                .uri(uri)
                .header(HeaderName::from_static("host"), HOST);
            if let Some(value) = auth {
                builder = builder.header(header::AUTHORIZATION, value);
            }
            let request = builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"revision":"x","change":{"kind":"remove","index":0}}"#,
                ))
                .expect("request builds");
            router_with_security(state, security)
                .oneshot(request)
                .await
                .expect("router responds")
                .status()
        }
    };

    for (method, uri) in [
        ("GET", "/api/budget/lines"),
        ("PUT", "/api/budget/lines/main.journal"),
        ("POST", "/api/budget/file"),
        ("GET", "/api/budget/reference?account=expenses:food"),
        ("GET", "/api/budget/gaps"),
    ] {
        assert_eq!(
            probe(method, uri, None).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} without a token must be 401"
        );
        assert_ne!(
            probe(method, uri, Some("Bearer integration-test-token")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with the token must not be 401"
        );
    }
}

/// No response ever echoes where the journal lives on disk.
#[tokio::test]
async fn no_response_body_contains_an_absolute_path() {
    let tree = Tree::budgeted();
    let root = tree.dir.path().to_string_lossy().into_owned();

    let mut bodies = Vec::new();
    let (_, body) = get(&tree, "/api/budget/lines").await;
    bodies.push(body.to_string());
    let (_, body) = get(&tree, "/api/budget/reference?account=expenses:food").await;
    bodies.push(body.to_string());
    let (_, body) = get(&tree, "/api/budget/gaps?end=2026-01-31&count=1").await;
    bodies.push(body.to_string());
    let (_, body) = send_json(&tree, "POST", "/api/budget/file", json!({})).await;
    bodies.push(body.to_string());
    let (_, body) = send_json(
        &tree,
        "PUT",
        "/api/budget/lines/main.journal",
        json!({"revision": "wrong", "change": {"kind": "remove", "index": 0}}),
    )
    .await;
    bodies.push(body.to_string());

    for body in bodies {
        assert!(
            !body.contains(&root),
            "a response leaked the journal's location: {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// Annualised amounts and the joinable rule (plan 26 B6)
// ---------------------------------------------------------------------------

/// `{mantissa, places}` (wire) or `{m, p}` (golden) → a value-comparable pair.
fn canonical_dec(value: &Value) -> (i128, u32) {
    let (mantissa, places) = match (value.get("mantissa"), value.get("m")) {
        (Some(m), _) => (m, &value["places"]),
        (_, Some(m)) => (m, &value["p"]),
        _ => panic!("not a decimal: {value}"),
    };
    let mut mantissa: i128 = mantissa
        .as_str()
        .expect("string mantissa")
        .parse()
        .expect("mantissa");
    let mut places = u32::try_from(places.as_u64().expect("places")).expect("places");
    while places > 0 && mantissa % 10 == 0 {
        mantissa /= 10;
        places -= 1;
    }
    (mantissa, places)
}

fn canonical_mixed(value: &Value) -> BTreeMap<String, (i128, u32)> {
    value
        .as_object()
        .expect("mixed amount")
        .iter()
        .map(|(commodity, qty)| (commodity.clone(), canonical_dec(qty)))
        .filter(|(_, (mantissa, _))| *mantissa != 0)
        .collect()
}

/// The listing's `annual` and `joinable` reproduce what the SPA's
/// `budget/sort.ts annualised` and `budget/target.ts joinableRule` (as they
/// were before plan 26 B6 moved them here) computed
/// over the same journals — `fixtures/budget-summary/budget-listing.json`,
/// CAPTURED from the TypeScript before it was deleted.
#[tokio::test]
async fn listing_annual_and_joinable_match_the_captured_typescript() {
    let path = common::fixtures_dir().join("budget-summary/budget-listing.json");
    let golden: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("readable")).expect("JSON");
    let mut goals = 0;
    for entry in golden["journals"].as_array().expect("journals") {
        let rel = entry["journal"].as_str().expect("journal");
        let state = AppState::from_journal_path(common::fixtures_dir().join(rel)).expect("opens");
        let request = Request::builder()
            .method("GET")
            .uri("/api/budget/lines")
            .body(Body::empty())
            .expect("request builds");
        let (status, body) = send(router_with_state(state), request).await;
        assert_eq!(status, StatusCode::OK, "{rel}");
        let listing = json_or_text(&body);
        for want in entry["goals"].as_array().expect("goals") {
            let journal_id = want["journalId"].as_str().expect("journalId");
            let index = want["index"].as_u64().expect("index");
            let goal = listing["files"]
                .as_array()
                .expect("files")
                .iter()
                .filter(|file| file["journalId"] == journal_id)
                .flat_map(|file| file["rules"].as_array().expect("rules"))
                .flat_map(|rule| rule["lines"].as_array().expect("lines"))
                .find(|line| line["index"].as_u64() == Some(index))
                .unwrap_or_else(|| panic!("{rel}: no goal {journal_id}#{index}"));
            assert_eq!(goal["account"], want["account"], "{rel}: goal {index}");
            match (&goal["annual"], &want["annual"]) {
                (Value::Null, Value::Null) => {}
                (got, expected) => assert_eq!(
                    canonical_mixed(got),
                    canonical_mixed(expected),
                    "{rel}: {journal_id}#{index} annual"
                ),
            }
            goals += 1;
        }
        for (period, want) in want_joinable(entry) {
            assert_eq!(
                listing["joinable"]
                    .get(period)
                    .cloned()
                    .unwrap_or(Value::Null),
                want,
                "{rel}: joinable {period}"
            );
        }
    }
    assert!(goals >= 20, "too few goals compared: {goals}");
}

fn want_joinable(entry: &Value) -> Vec<(&str, Value)> {
    entry["joinable"]
        .as_object()
        .expect("joinable")
        .iter()
        .map(|(period, target)| (period.as_str(), target.clone()))
        .collect()
}

/// The engine decides which rule a new goal joins: the first writable,
/// UNLOCKED rule of each period, in file order. A rule Ledgeline will not
/// rewrite (balanced-virtual postings) is passed over rather than named.
#[tokio::test]
async fn joinable_names_the_first_unlocked_rule_of_each_period() {
    let tree = Tree::with(
        "\
~ monthly  balanced
    [expenses:a]     $1
    [assets:b]

~ monthly  open
    (expenses:c)     $2

~ monthly  later
    (expenses:d)     $3

~ yearly  annual
    (expenses:e)    $40

~ every 2 weeks  fortnightly
    (expenses:f)     $5
",
    );
    let (status, body) = get(&tree, "/api/budget/lines").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["joinable"],
        json!({
            "monthly": {"journalId": "main.journal", "block": 1},
            "yearly": {"journalId": "main.journal", "block": 3},
        })
    );
    // Every goal carries its annualised magnitude — except the fortnightly
    // one, which is not ranked rather than guessed at.
    let annual: Vec<Value> = body["files"][0]["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .flat_map(|rule| rule["lines"].as_array().expect("lines").clone())
        .map(|line| line["annual"].clone())
        .collect();
    assert_eq!(annual[2], json!({"$": {"mantissa": "24", "places": 0}}));
    assert_eq!(annual[4], json!({"$": {"mantissa": "40", "places": 0}}));
    assert_eq!(annual[5], Value::Null);
}
