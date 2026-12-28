//! A scenario file's own declarations — its `account` directives, `commodity`
//! formats and `decimal-mark` — apply wherever the scenario is opened, run,
//! rendered or saved, as `hledger -f main.journal -f projection-x.journal`
//! applies them. Every request here is the page's: the served scenario handed
//! back.
//!
//! `LEDGELINE_HLEDGER_PROJECTION_CHECK=1` also runs hledger on the files.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{AppState, router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

const OPT_IN: &str = "LEDGELINE_HLEDGER_PROJECTION_CHECK";
const FILE: &str = "projection-case.journal";
const COPY: &str = "projection-copy.journal";

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A main journal with one scenario file beside it.
struct Books {
    dir: PathBuf,
    state: AppState,
}

impl Books {
    fn new(main: &str, scenario: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ledgeline-scenario-declarations/{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("main.journal"), main).expect("write main");
        std::fs::write(dir.join(FILE), scenario).expect("write scenario");
        let state = AppState::from_journal_path(dir.join("main.journal")).expect("books open");
        Self { dir, state }
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).expect("read")
    }

    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Value {
        let request = Request::builder()
            .method(method)
            .uri(format!("/api/projections/{path}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .expect("request");
        let response = router_with_state(self.state.clone())
            .oneshot(request)
            .await
            .expect("responds");
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "{method} {path}: {}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).expect("JSON")
    }

    /// The served file: `{revision, scenario, …}`, its `=` rules cut down to
    /// what a client sends back.
    async fn open(&self, file: &str) -> Value {
        let mut served = self.send("GET", file, None).await;
        let rules = served["scenario"]["autoRules"]
            .as_array_mut()
            .expect("autoRules");
        for rule in rules {
            *rule = json!({"block": rule["block"], "key": rule["key"], "raw": rule["raw"]});
        }
        served
    }

    /// Run `scenario` over January and February 2026. Its rules start in
    /// February, so each fires once.
    async fn run(&self, scenario: &Value) -> Value {
        let body = json!({
            "scenario": scenario, "asOf": "2026-02-10", "interval": "monthly", "count": 2,
            "lookback": 1, "journal": true
        });
        self.send("POST", "run", Some(&body)).await
    }

    async fn run_file(&self, file: &str) -> Value {
        self.run(&self.open(file).await["scenario"]).await
    }

    async fn save(&self, file: &str, revision: &Value, scenario: &Value) -> Value {
        let body = json!({"revision": revision, "scenario": scenario});
        self.send("PUT", file, Some(&body)).await
    }

    /// Save as `COPY`, as the page does: the open scenario, no revision.
    async fn save_as(&self) -> Value {
        let mut scenario = self.open(FILE).await["scenario"].clone();
        scenario["name"] = json!("Copy");
        self.save(COPY, &json!(""), &scenario).await
    }

    /// `hledger -f main -f FILE ARGS` over February, or `None` unless asked for.
    fn hledger(&self, file: &str, args: &[&str]) -> Option<String> {
        std::env::var_os(OPT_IN)?;
        let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
        let output = Command::new(hledger)
            .arg("--no-conf")
            .arg("-f")
            .arg(self.dir.join("main.journal"))
            .arg("-f")
            .arg(self.dir.join(file))
            .args(args)
            .args(["-b", "2026-02-01", "-e", "2026-03-01"])
            .arg("--forecast=2026-02-01..2026-03-01")
            .env("LC_ALL", "C.UTF-8")
            .env_remove("LEDGER_FILE")
            .output()
            .expect("hledger runs");
        assert!(
            output.status.success(),
            "hledger {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// hledger's `(account, amount)` rows of `bal --auto -N`.
    fn hledger_balances(&self, file: &str) -> Option<Vec<(String, String)>> {
        let csv = self.hledger(file, &["bal", "--auto", "-N", "-O", "tsv"])?;
        Some(
            csv.lines()
                .skip(1)
                .filter_map(|line| line.split_once('\t'))
                .map(|(account, amount)| (account.to_string(), amount.to_string()))
                .collect(),
        )
    }
}

impl Drop for Books {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every generated posting: account, commodity and quantity.
fn postings(run: &Value) -> Vec<(String, String, f64)> {
    run["journal"]["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .flat_map(|entry| entry["txn"]["postings"].as_array().expect("postings"))
        .map(|posting| {
            let amount = &posting["amounts"][0];
            let mantissa: f64 = amount["qty"]["m"].as_str().expect("m").parse().expect("m");
            let places = i32::try_from(amount["qty"]["p"].as_i64().expect("p")).expect("p");
            (
                posting["account"].as_str().expect("account").to_string(),
                amount["commodity"].as_str().expect("commodity").to_string(),
                mantissa / 10_f64.powi(places),
            )
        })
        .collect()
}

fn posted(run: &Value, account: &str) -> Vec<f64> {
    postings(run)
        .into_iter()
        .filter(|(name, _, _)| name == account)
        .map(|(_, _, quantity)| quantity)
        .collect()
}

fn warnings(run: &Value) -> Vec<&str> {
    run["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .map(|warning| warning.as_str().expect("text"))
        .collect()
}

/// `scenario` with the first line's typed magnitude changed.
fn with_entry(mut scenario: Value, mantissa: &str, places: u32) -> Value {
    scenario["lines"][0]["entry"] = json!({"mantissa": mantissa, "places": places});
    scenario
}

const MAIN: &str = "\
commodity $1,000.00
commodity €1,000.00

2025-12-05 rent
    expenses:rent      $4200
    assets:checking

2026-01-05 rent
    expenses:rent      $4200
    assets:checking
";

/// `gigs`, `upkeep` and `amex` suggest no type, and only the scenario
/// declares one.
const SIDE_WORK: &str = "\
; projection: Side work
account gigs     ; type: R
account upkeep   ; type: X
account amex     ; type: L

~ monthly from 2026-02-01
    assets:checking     $100.00
    gigs

~ monthly from 2026-02-01
    upkeep               $30.00
    amex
";

#[tokio::test]
async fn the_statements_use_the_types_only_the_scenario_declares() {
    let books = Books::new(MAIN, SIDE_WORK);
    let run = books.run_file(FILE).await;
    let income = run["incomeStatement"].to_string();
    let balance = run["balanceSheet"].to_string();
    for account in ["gigs", "upkeep"] {
        assert!(income.contains(&format!("\"{account}\"")), "{income}");
    }
    assert!(balance.contains("\"amex\""), "{balance}");
    if let Some(is) = books.hledger(FILE, &["is"]) {
        assert!(is.contains("gigs") && is.contains("upkeep"), "{is}");
        assert!(books.hledger(FILE, &["bs"]).expect("bs").contains("amex"));
    }
}

/// A type applies to the main journal's postings too, in hledger and here,
/// and one scenario's types never reach another's run.
#[tokio::test]
async fn a_scenario_s_type_covers_the_actual_columns_and_no_other_run() {
    let main = format!("{MAIN}\n2025-12-06 early gig\n    assets:checking  $50\n    gigs\n");
    let books = Books::new(&main, SIDE_WORK);
    let bare = books
        .run(&json!({"name": "", "lines": [], "events": []}))
        .await;
    assert!(!bare["incomeStatement"].to_string().contains("\"gigs\""));
    let typed = books.run_file(FILE).await;
    let actual = &typed["incomeStatement"]["netIncome"]["values"][0]["$"];
    // $50 earned, less $4200 rent.
    assert_eq!(actual["mantissa"], "-4150", "{typed}");
    let again = books
        .run(&json!({"name": "", "lines": [], "events": []}))
        .await;
    assert_eq!(bare["incomeStatement"], again["incomeStatement"]);
}

#[tokio::test]
async fn save_as_keeps_the_accounts_the_scenario_declares() {
    let books = Books::new(MAIN, SIDE_WORK);
    let saved = books.save_as().await;
    let copy = books.read(COPY);
    for line in [
        "account gigs  ; type: R\n",
        "account upkeep  ; type: X\n",
        "account amex  ; type: L\n",
    ] {
        assert!(copy.contains(line), "{copy}");
    }
    let original = books.open(FILE).await;
    assert_eq!(
        saved["scenario"]["accountTypes"],
        original["scenario"]["accountTypes"]
    );
    assert_eq!(
        books.run_file(COPY).await["incomeStatement"],
        books.run_file(FILE).await["incomeStatement"]
    );
    if let Some(copied) = books.hledger(COPY, &["is"]) {
        assert_eq!(Some(copied), books.hledger(FILE, &["is"]));
    }
    // A save of the copy changes nothing but its date.
    let undated = |text: &str| text.lines().filter(|l| !l.starts_with("; updated")).count();
    books
        .save(COPY, &saved["revision"], &saved["scenario"])
        .await;
    assert_eq!(undated(&books.read(COPY)), undated(&copy));
}

/// What the main journal declares the same way isn't repeated: opening a
/// budget file that includes a chart of accounts and saving it under a
/// new name must not copy the chart.
#[tokio::test]
async fn save_as_leaves_out_what_the_main_journal_declares_the_same_way() {
    let main = format!("account gigs  ; type: R\n{MAIN}");
    let books = Books::new(&main, SIDE_WORK);
    books.save_as().await;
    let copy = books.read(COPY);
    assert!(!copy.contains("account gigs"), "{copy}");
    assert!(copy.contains("account upkeep  ; type: X\n"), "{copy}");
}

/// The rule's `€1,500` is fifteen hundred, and hledger reads it as 1.5
/// without a `commodity` line.
#[tokio::test]
async fn a_save_declares_a_currency_only_an_auto_rule_uses() {
    let scenario = "\
~ monthly from 2026-02-01
    expenses:rent     $4200
    assets:checking

= expenses:rent tag:_generated-transaction
    expenses:fee     €1,500
    assets:checking
";
    let books = Books::new(MAIN, scenario);
    let opened = books.open(FILE).await;
    books
        .save(FILE, &opened["revision"], &opened["scenario"])
        .await;
    let text = books.read(FILE);
    assert!(text.contains("commodity €1,000.00\n"), "{text}");
    assert_eq!(
        posted(&books.run_file(FILE).await, "expenses:fee"),
        [1500.0]
    );
    if let Some(rows) = books.hledger_balances(FILE) {
        assert!(
            rows.contains(&("expenses:fee".into(), "€1500.00".into())),
            "{rows:?}"
        );
    }
}

/// A currency only a cost is stated in is one the file uses too.
#[tokio::test]
async fn a_save_declares_a_currency_only_a_cost_uses() {
    let scenario = "\
~ monthly from 2026-02-01
    assets:shares     2 ACME @ €1,500
    assets:checking
";
    let books = Books::new(MAIN, scenario);
    let opened = books.open(FILE).await;
    books
        .save(FILE, &opened["revision"], &opened["scenario"])
        .await;
    let text = books.read(FILE);
    assert!(text.contains("commodity €1,000.00\n"), "{text}");
    if let Some(rows) = books.hledger_balances(FILE) {
        assert!(
            rows.contains(&("assets:shares".into(), "2 ACME".into())),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|(account, amount)| account == "assets:checking" && amount.contains("€-3000")),
            "{rows:?}"
        );
    }
}

#[tokio::test]
async fn a_run_reads_a_rule_under_the_scenario_s_own_commodity_format() {
    let scenario = "\
commodity 1.000,00 EUR

~ monthly from 2026-02-01
    expenses:rent     200,00 EUR
    assets:checking

= expenses:rent tag:_generated-transaction
    expenses:tax     1.500 EUR
    assets:checking  -1.500 EUR
";
    let books = Books::new(MAIN, scenario);
    let served = books.open(FILE).await;
    assert_eq!(
        posted(&books.run(&served["scenario"]).await, "expenses:tax"),
        [1500.0]
    );
    books.save_as().await;
    assert!(books.read(COPY).contains("commodity 1.000,00 EUR\n"));
    assert_eq!(
        posted(&books.run_file(COPY).await, "expenses:tax"),
        [1500.0]
    );
    if let Some(rows) = books.hledger_balances(FILE) {
        assert!(
            rows.contains(&("expenses:tax".into(), "1500,00 EUR".into())),
            "{rows:?}"
        );
        assert_eq!(Some(rows), books.hledger_balances(COPY));
    }
}

/// The scenario's own `decimal-mark` outranks the main journal's
/// `commodity $1,000.00`: its `$100,00` is a hundred dollars.
const DECIMAL_COMMA: &str = "\
; projection: Decimal comma
decimal-mark ,

~ monthly from 2026-02-01
    assets:checking     $100,00
    revenue:sales

= revenue:sales tag:_generated-transaction
    (expenses:fee)     $1,50

; ~ monthly from 2026-02-01
;     assets:checking     $7,25
;     revenue:tips
";

#[tokio::test]
async fn a_decimal_comma_scenario_runs_saves_and_copies_as_written() {
    let books = Books::new(MAIN, DECIMAL_COMMA);
    let opened = books.open(FILE).await;
    let run = books.run(&opened["scenario"]).await;
    assert_eq!(posted(&run, "assets:checking"), [100.0]);
    assert_eq!(posted(&run, "expenses:fee"), [1.5]);
    // The commented-out rule is read under the same mark.
    assert_eq!(
        opened["scenario"]["lines"][1]["amount"]["quantity"],
        json!({"mantissa": "725", "places": 2})
    );

    // The amount as the form sends it back: a number, in the journal's own
    // `$` style. It is written with the file's mark.
    let edited = with_entry(opened["scenario"].clone(), "123450", 2);
    let saved = books.save(FILE, &opened["revision"], &edited).await;
    let text = books.read(FILE);
    assert!(text.contains("$1234,50"), "{text}");
    assert!(!text.contains("commodity"), "{text}");
    assert_eq!(
        posted(&books.run(&saved["scenario"]).await, "assets:checking"),
        [1234.5]
    );

    books.save_as().await;
    let copy = books.read(COPY);
    assert!(copy.contains("decimal-mark ,\n"), "{copy}");
    assert_eq!(
        postings(&books.run_file(COPY).await),
        postings(&books.run_file(FILE).await)
    );
    if let Some(rows) = books.hledger_balances(COPY) {
        assert!(
            rows.contains(&("assets:checking".into(), "$1234.50".into())),
            "{rows:?}"
        );
        assert_eq!(Some(rows), books.hledger_balances(FILE));
    }
}

/// The dialog's "Writes:" preview is the text the save writes.
#[tokio::test]
async fn a_render_writes_an_amount_with_the_scenario_s_decimal_mark() {
    let books = Books::new(MAIN, DECIMAL_COMMA);
    let mut scenario = with_entry(books.open(FILE).await["scenario"].clone(), "123450", 2);
    let key = scenario["lines"][0]["group"].clone();
    let own: Vec<Value> = scenario["layout"]
        .as_array()
        .expect("layout")
        .iter()
        .filter(|item| item["key"] == key)
        .cloned()
        .collect();
    scenario["layout"] = json!(own);
    let rendered = books
        .send(
            "POST",
            "render",
            Some(&json!({"scenario": scenario, "key": key})),
        )
        .await;
    let text = rendered["text"].as_str().expect("text");
    assert!(text.contains("$1234,50"), "{text}");
}

/// An `=` rule's `tag:` sees the tags of the scenario's own `account`
/// directives, and not the main journal's, as hledger has it.
#[tokio::test]
async fn a_tag_rule_sees_the_scenario_s_own_account_tags() {
    let entries = "\
~ monthly from 2026-02-01  lunch
    expenses:food:lunch     $100
    assets:checking

= tag:taxable tag:_generated-transaction
    liabilities:tax     *0.1
    expenses:tax       *-0.1
";
    let account = "account expenses:food  ; taxable: yes\n\n";
    for (main, scenario, taxed) in [
        (MAIN.to_string(), format!("{account}{entries}"), true),
        (format!("{account}{MAIN}"), entries.to_string(), false),
        // Declared in both: the main journal's says nothing here, so the
        // scenario's still has to travel.
        (
            format!("{account}{MAIN}"),
            format!("{account}{entries}"),
            true,
        ),
    ] {
        let books = Books::new(&main, &scenario);
        let want: &[f64] = if taxed { &[10.0] } else { &[] };
        assert_eq!(
            posted(&books.run_file(FILE).await, "liabilities:tax"),
            want,
            "{main}{scenario}"
        );
        books.save_as().await;
        assert_eq!(posted(&books.run_file(COPY).await, "liabilities:tax"), want);
        for file in [FILE, COPY] {
            if let Some(rows) = books.hledger_balances(file) {
                let posts = rows.iter().any(|(account, _)| account == "liabilities:tax");
                assert_eq!(posts, taxed, "{file}: {rows:?}");
            }
        }
    }
}

/// Declared in the scenario, or used by a main journal `~` rule, is known.
/// Posted to only by an `=` rule is not.
#[tokio::test]
async fn only_a_rule_account_nothing_names_is_warned_about() {
    let main = format!(
        "{MAIN}
~ monthly
    expenses:planned    $10
    assets:checking

= expenses:rent
    (expenses:tpyo)    $1
"
    );
    let scenario = "\
account expenses:fee
account liabilities:fee

~ monthly from 2026-02-01
    expenses:rent     $4200
    assets:checking

= expenses:rent tag:_generated-transaction
    expenses:fee       *0.1
    liabilities:fee   *-0.1
    (expenses:planned)  $1
    (expenses:tpyo)     $1
";
    let books = Books::new(&main, scenario);
    let run = books.run_file(FILE).await;
    let spelling: Vec<&str> = warnings(&run)
        .into_iter()
        .filter(|warning| warning.contains("check the spelling"))
        .collect();
    assert_eq!(spelling.len(), 1, "{spelling:?}");
    assert!(spelling[0].contains("`expenses:tpyo`"), "{spelling:?}");
}

#[tokio::test]
async fn a_plain_number_in_a_rule_is_not_an_unpriced_currency() {
    let main = format!("P 2025-12-01 EUR $1.10\n{MAIN}");
    let scenario = |amount: &str| {
        format!(
            "~ monthly from 2026-02-01
    expenses:rent     $4200
    assets:checking

= expenses:rent tag:_generated-transaction
    (expenses:rent:fee)     {amount}
"
        )
    };
    let plain = Books::new(&main, &scenario("2"));
    let run = plain.run_file(FILE).await;
    assert!(
        !warnings(&run).iter().any(|text| text.contains("partly in")),
        "{run}"
    );
    let stranger = Books::new(&main, &scenario("2 XYZ"));
    let run = stranger.run_file(FILE).await;
    assert!(
        warnings(&run)
            .iter()
            .any(|text| text.contains("partly in XYZ,")),
        "{run}"
    );
}

/// The declarations are text from a client, so nothing but the four
/// directives gets as far as the parser.
#[tokio::test]
async fn a_declaration_that_is_not_one_is_refused() {
    let books = Books::new(MAIN, SIDE_WORK);
    let mut scenario = books.open(FILE).await["scenario"].clone();
    scenario["declarations"] = json!("account gigs\ninclude main.journal\n");
    let request = Request::builder()
        .method("POST")
        .uri("/api/projections/run")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"scenario": scenario}).to_string()))
        .expect("request");
    let response = router_with_state(books.state.clone())
        .oneshot(request)
        .await
        .expect("responds");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
