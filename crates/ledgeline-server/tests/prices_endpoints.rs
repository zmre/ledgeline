//! The `/api/prices/{status,update}` HTTP surface — the Holdings tab's
//! "Update prices" button.
//!
//! Hermetic like `budget_endpoints.rs`: no real network call ever happens here.
//! `FakeFeed` stands in for Yahoo Finance, injected through
//! `AppState::with_price_source` — the one seam this route family adds on top
//! of the write-path pattern `budget_endpoints.rs` already pins.
//!
//! The properties this file exists to pin, in order of how much a regression
//! would cost:
//!
//! 1. **A fetched price lands as a `P` line in the journal's own style**, and
//!    nothing else in the file moves.
//! 2. **A price already on record for the fetched date is never duplicated.**
//! 3. **Each price goes to its commodity's own file**: the file already
//!    holding its newest prices, else `prices/<SYM>.prices` when the journal
//!    reads that layout (created, with one `include`, for a journal with no
//!    prices at all), else the named or default file.
//! 4. **Creating a prices file never overwrites anything**, and a write that
//!    finds a file changed underneath it writes nothing anywhere.
//! 5. **The token guard covers both routes**, one of which writes to disk.
//! 6. **The automatic updater** fetches only what the journal is missing,
//!    inserts it in date order, never makes the first-file decision, and
//!    backs off when rate-limited — driven one tick at a time through
//!    `AppState::run_auto_prices_once` with a fixed clock.

mod common;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{
    AccessToken, AppDirs, AppState, ChartReply, FetchedPrice, Instrument, PriceFeed, Security,
    YahooError, router_with_security, router_with_state,
};
use ledgeline_core::Dec;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// The fake quote source
// ---------------------------------------------------------------------------

/// One canned answer [`FakeFeed`] gives for a ticker.
#[derive(Clone)]
enum FakeQuote {
    /// A usable close: `(date, quantity)`.
    Price(&'static str, Dec),
    /// Fetched fine, nothing usable — `Ok(None)`.
    NotFound,
    /// The request itself failed.
    Error,
}

/// One canned answer [`FakeFeed::daily_closes`] gives for a ticker.
#[derive(Clone)]
enum FakeHistory {
    /// These completed closes, `(date, quantity)`, ascending.
    Closes(Vec<(&'static str, Dec)>),
    /// Yahoo said "slow down".
    RateLimited,
}

/// What [`FakeFeed::during_fetch`] runs.
type FetchHook = dyn Fn(&str) + Send + Sync;

/// A [`PriceFeed`] that never touches the network: every ticker's answer is
/// decided up front by the test, and every history request is counted, so a
/// test can prove a tick made NO request.
struct FakeFeed {
    quotes: HashMap<&'static str, FakeQuote>,
    history: HashMap<&'static str, FakeHistory>,
    /// What each ticker's reply says it is; none by default.
    instruments: HashMap<&'static str, Instrument>,
    /// The currency each ticker's reply says its prices are in. Like
    /// Yahoo's, every reply says: `USD` unless set here, and nothing for a
    /// ticker in `silent`.
    currencies: HashMap<&'static str, &'static str>,
    /// Tickers whose replies don't say their currency.
    silent: Vec<&'static str>,
    requests: Arc<AtomicUsize>,
    /// Run with each ticker as it is fetched: a test's way to change the
    /// journal while a fetch is in flight.
    during_fetch: Option<Arc<FetchHook>>,
}

impl FakeFeed {
    fn new(quotes: impl IntoIterator<Item = (&'static str, FakeQuote)>) -> Self {
        Self {
            quotes: quotes.into_iter().collect(),
            history: HashMap::new(),
            instruments: HashMap::new(),
            currencies: HashMap::new(),
            silent: Vec::new(),
            requests: Arc::default(),
            during_fetch: None,
        }
    }

    /// Run `hook` with each ticker fetched, mid-fetch.
    fn during_fetch(mut self, hook: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.during_fetch = Some(Arc::new(hook));
        self
    }

    /// Every reply for `ticker` says it is `kind` named `name`.
    fn instrument(mut self, ticker: &'static str, kind: &str, name: &str) -> Self {
        self.instruments.insert(
            ticker,
            Instrument {
                instrument_type: Some(kind.to_string()),
                name: Some(name.to_string()),
                exchange: Some(
                    if kind == "CRYPTOCURRENCY" {
                        "CCC"
                    } else {
                        "NYSEArca"
                    }
                    .to_string(),
                ),
            },
        );
        self
    }

    /// Every reply for `ticker` says its prices are in `currency`.
    fn currency(mut self, ticker: &'static str, currency: &'static str) -> Self {
        self.currencies.insert(ticker, currency);
        self
    }

    /// Every reply for `ticker` leaves its currency out.
    fn no_currency(mut self, ticker: &'static str) -> Self {
        self.silent.push(ticker);
        self
    }

    /// What a reply for `ticker` says its prices are in.
    fn currency_of(&self, ticker: &str) -> Option<String> {
        if self.silent.contains(&ticker) {
            return None;
        }
        let currency = self.currencies.get(ticker).copied().unwrap_or("USD");
        Some(currency.to_string())
    }

    fn with_history(history: impl IntoIterator<Item = (&'static str, FakeHistory)>) -> Self {
        Self {
            history: history.into_iter().collect(),
            ..Self::new([])
        }
    }
}

#[async_trait]
impl PriceFeed for FakeFeed {
    async fn latest_close(
        &self,
        ticker: &str,
        _as_of: &str,
    ) -> Result<Option<FetchedPrice>, YahooError> {
        if let Some(hook) = &self.during_fetch {
            hook(ticker);
        }
        match self.quotes.get(ticker) {
            Some(FakeQuote::Price(date, quantity)) => Ok(Some(FetchedPrice {
                date: (*date).to_string(),
                quantity: *quantity,
            })),
            Some(FakeQuote::NotFound) | None => Ok(None),
            Some(FakeQuote::Error) => Err(YahooError::Http("fake network failure".to_string())),
        }
    }

    async fn daily_closes(
        &self,
        ticker: &str,
        from: &str,
    ) -> Result<Vec<FetchedPrice>, YahooError> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = &self.during_fetch {
            hook(ticker);
        }
        match self.history.get(ticker) {
            Some(FakeHistory::Closes(closes)) => Ok(closes
                .iter()
                .filter(|(date, _)| *date >= from)
                .map(|(date, quantity)| FetchedPrice {
                    date: (*date).to_string(),
                    quantity: *quantity,
                })
                .collect()),
            Some(FakeHistory::RateLimited) => Err(YahooError::RateLimited("fake 429".to_string())),
            None => Ok(Vec::new()),
        }
    }

    async fn latest_close_and_quote(
        &self,
        ticker: &str,
        as_of: &str,
    ) -> Result<ChartReply<Option<FetchedPrice>>, YahooError> {
        Ok(ChartReply {
            instrument: self.instruments.get(ticker).cloned(),
            currency: self.currency_of(ticker),
            ..ChartReply::bare(self.latest_close(ticker, as_of).await?)
        })
    }

    async fn daily_closes_and_quote(
        &self,
        ticker: &str,
        from: &str,
    ) -> Result<ChartReply<Vec<FetchedPrice>>, YahooError> {
        Ok(ChartReply {
            instrument: self.instruments.get(ticker).cloned(),
            currency: self.currency_of(ticker),
            ..ChartReply::bare(self.daily_closes(ticker, from).await?)
        })
    }
}

fn dec(mantissa: i128, places: u32) -> Dec {
    Dec { mantissa, places }
}

// ---------------------------------------------------------------------------
// The scratch tree
// ---------------------------------------------------------------------------

/// A held stock with no existing price directive anywhere in the journal, so
/// `PriceDb::base_commodity()` has nothing to key off and the engine falls
/// back to `$` — matching what a brand new journal looks like before its
/// first price update.
const JOURNAL: &str = "\
commodity 1.0000 AAPL

2026-01-05 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:cash
";

/// What [`Tree::with_prices_journal`]'s `prices.journal` starts as.
const PRICES_HEADER: &str = "; Market prices.\n";

/// AAPL closed at $228.00 on 2026-06-30.
fn aapl_feed() -> FakeFeed {
    FakeFeed::new([("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2)))])
}

struct Tree {
    dir: TempDir,
    state: AppState,
    /// How many history requests the fake feed has answered.
    requests: Arc<AtomicUsize>,
}

impl Tree {
    fn with(text: &str, feed: FakeFeed) -> Self {
        Self::with_files(text, &[], feed)
    }

    /// `main.journal` plus any `include`d files it names, all written before the
    /// first parse — the only way a test can present a journal whose prices
    /// already live somewhere other than the root.
    fn with_files(text: &str, extra: &[(&str, &str)], feed: FakeFeed) -> Self {
        let dir = TempDir::new().expect("temp dir");
        for (name, body) in extra {
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create the file's folder");
            }
            std::fs::write(path, body).expect("write included journal");
        }
        std::fs::write(dir.path().join("main.journal"), text).expect("write journal");
        let requests = Arc::clone(&feed.requests);
        // A scratch config dir: the status route reads the effective
        // `autoPrices` setting, and the developer's own `ui-prefs.toml` must
        // never decide a test.
        let state = AppState::from_journal_path(dir.path().join("main.journal"))
            .expect("the scratch journal opens")
            .with_app_dirs(AppDirs::under(dir.path().join("app")))
            .with_price_source(Arc::new(feed));
        Self {
            dir,
            state,
            requests,
        }
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn held() -> Self {
        Self::with(JOURNAL, aapl_feed())
    }

    /// `text` with an included `prices.journal` holding no price yet: a symbol
    /// with no prices of its own goes there when the update names it.
    fn with_prices_journal(text: &str, feed: FakeFeed) -> Self {
        Self::with_files(
            &format!("{text}\ninclude prices.journal\n"),
            &[("prices.journal", PRICES_HEADER)],
            feed,
        )
    }

    /// [`Tree::held`] with [`Tree::with_prices_journal`]'s file.
    fn held_with_prices_journal() -> Self {
        Self::with_prices_journal(JOURNAL, aapl_feed())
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
}

// ---------------------------------------------------------------------------
// HTTP helpers (same shape as budget_endpoints.rs)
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

async fn post_json(tree: &Tree, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).expect("serialize")))
        .expect("request builds");
    let (status, text) = send(tree.router(), request).await;
    (status, json_or_text(&text))
}

/// One symbol's result out of an update response, by symbol.
fn result_for<'a>(body: &'a Value, symbol: &str) -> &'a Value {
    body["results"]
        .as_array()
        .expect("results is an array")
        .iter()
        .find(|result| result["symbol"] == json!(symbol))
        .unwrap_or_else(|| panic!("no result for {symbol} in {body}"))
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

/// A journal with a held stock and no price directives anywhere: the symbol is
/// listed with no `yahoo:` override, and its first price goes to a new file of
/// its own, `prices/AAPL.prices`.
#[tokio::test]
async fn status_routes_a_first_price_to_a_new_file_of_its_own() {
    let tree = Tree::held();
    let (status, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["quoteCommodity"], json!("$"));
    assert_eq!(
        body["symbols"],
        json!([{"symbol": "AAPL", "yahooTicker": "AAPL"}])
    );
    assert_eq!(
        body["routes"],
        json!([{"symbol": "AAPL", "journalId": "prices/AAPL.prices", "create": true}])
    );
    assert!(
        !tree.path("prices").exists(),
        "a status read writes nothing"
    );
}

/// A commodity's `yahoo:` tag overrides the ticker a quote is fetched as —
/// the case this whole feature exists for: an hledger symbol (like the real
/// `BRK'B`) that Yahoo Finance knows by a different one.
#[tokio::test]
async fn status_reads_the_commoditys_yahoo_tag() {
    let journal = "\
commodity 1.0000 BRKB ; yahoo: BRK-B

2026-01-05 buy berkshire
    assets:broker    5 BRKB @ $400.00
    assets:cash
";
    let tree = Tree::with(journal, FakeFeed::new([]));
    let (status, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["symbols"],
        json!([{"symbol": "BRKB", "yahooTicker": "BRK-B"}])
    );
}

/// Prices already on record in a file that is NOT called `prices.journal` —
/// `history.journal`, `kurse.journal`, whatever this user named it. That file
/// is the default target and no new one may be offered, because "where do
/// prices live" is answered by `P` directives, never by a filename.
#[tokio::test]
async fn status_targets_an_existing_price_file_whatever_it_is_called() {
    let main = "\
commodity 1.0000 AAPL

include history.journal

2026-01-05 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:cash
";
    let tree = Tree::with_files(
        main,
        &[("history.journal", "P 2026-06-01 AAPL $220.00\n")],
        FakeFeed::new([("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2)))]),
    );

    let (status, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["routes"],
        json!([{"symbol": "AAPL", "journalId": "history.journal", "create": false}]),
        "a journal that already prices things must never be offered a second prices file"
    );

    // …and an update lands there, naming no file, leaving the root journal
    // untouched.
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "AAPL")["outcome"], json!("updated"));
    assert_eq!(
        result_for(&body, "AAPL")["journalId"],
        json!("history.journal")
    );
    assert!(body.get("includedAs").is_none(), "{body}");
    assert_eq!(
        tree.read("history.journal"),
        "P 2026-06-01 AAPL $220.00\nP 2026-06-30 AAPL $228.00\n"
    );
    assert_eq!(
        tree.read("main.journal"),
        main,
        "the root journal is untouched"
    );
    assert!(!tree.path("prices").exists());
}

/// The button inserts in date order too: a fetched close OLDER than a price
/// already in the file (a back-dated `P` line someone typed) goes before it,
/// not at the end.
#[tokio::test]
async fn an_update_inserts_the_new_price_in_date_order() {
    let main = "\
commodity 1.0000 AAPL

include history.journal

2026-01-05 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:cash
";
    let history = "; prices\nP 2026-06-01 AAPL $220.00\nP 2026-07-15 AAPL $231.00\n";
    let tree = Tree::with_files(
        main,
        &[("history.journal", history)],
        FakeFeed::new([("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2)))]),
    );
    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "history.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("history.journal"),
        "; prices\nP 2026-06-01 AAPL $220.00\nP 2026-06-30 AAPL $228.00\nP 2026-07-15 AAPL $231.00\n"
    );
}

/// A `duplicate` reports the SAME rounded price an `updated` would have
/// written, not the raw `f64` tail the feed answered with.
#[tokio::test]
async fn a_duplicate_reports_the_rounded_price_an_update_would_have_written() {
    let tree = Tree::with_prices_journal(
        JOURNAL,
        FakeFeed::new([(
            "AAPL",
            FakeQuote::Price("2026-06-30", dec(3_668_500_061_035, 10)),
        )]),
    );
    std::fs::write(
        tree.path("prices.journal"),
        "; Market prices.\nP 2026-06-30 AAPL $366.85\n",
    )
    .expect("seed an existing price");

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = result_for(&body, "AAPL");
    assert_eq!(result["outcome"], json!("duplicate"));
    assert_eq!(result["price"], json!({"mantissa": "36685", "places": 2}));
}

// ---------------------------------------------------------------------------
// Where each price goes
// ---------------------------------------------------------------------------

/// A journal with no prices anywhere: the first press creates `prices/`, one
/// file per symbol, and ONE `include prices/*.prices` at the end of the main
/// journal. A second press finds the file and adds nothing to the main journal.
#[tokio::test]
async fn a_first_update_creates_a_prices_file_per_symbol_and_includes_them() {
    let tree = Tree::held();
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["includedAs"], json!("include prices/*.prices"));
    let result = result_for(&body, "AAPL");
    assert_eq!(result["outcome"], json!("updated"));
    assert_eq!(result["journalId"], json!("prices/AAPL.prices"));
    let files: Vec<&Value> = body["files"].as_array().expect("files").iter().collect();
    assert!(
        files
            .iter()
            .any(|file| file["journalId"] == json!("prices/AAPL.prices")
                && file["priceCount"] == json!(1)),
        "{body}"
    );

    let written = tree.read("prices/AAPL.prices");
    assert!(
        written.starts_with("; Market prices for AAPL,"),
        "{written}"
    );
    assert!(
        written.ends_with("\nP 2026-06-30 AAPL $228.00\n"),
        "{written}"
    );
    assert_eq!(
        tree.read("main.journal"),
        format!("{JOURNAL}include prices/*.prices\n")
    );

    let (_, status) = get(&tree, "/api/prices/status").await;
    assert_eq!(
        status["routes"],
        json!([{"symbol": "AAPL", "journalId": "prices/AAPL.prices", "create": false}])
    );

    let (_, again) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(result_for(&again, "AAPL")["outcome"], json!("duplicate"));
    assert!(again.get("includedAs").is_none(), "{again}");
    assert_eq!(
        tree.read("main.journal"),
        format!("{JOURNAL}include prices/*.prices\n"),
        "one include, however many presses"
    );
}

/// A journal that already reads `prices/*.prices`: a newly held symbol gets
/// its own new file there, the main journal is left alone, and a symbol
/// already priced keeps its file. The automatic updater may do the same —
/// the user chose the layout.
#[tokio::test]
async fn a_newly_held_symbol_gets_its_own_file_in_an_included_prices_directory() {
    let main = "\
include prices/*.prices

2026-01-05 buy
    assets:broker    10 AAPL @ $200.00
    assets:broker    2 MSFT @ $400.00
    assets:cash
";
    let tree = Tree::with_files(
        main,
        &[("prices/AAPL.prices", "P 2026-06-01 AAPL $220.00\n")],
        FakeFeed::new([
            ("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2))),
            ("MSFT", FakeQuote::Price("2026-06-30", dec(41000, 2))),
        ]),
    );
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        result_for(&body, "MSFT")["journalId"],
        json!("prices/MSFT.prices")
    );
    assert_eq!(
        result_for(&body, "AAPL")["journalId"],
        json!("prices/AAPL.prices")
    );
    assert!(body.get("includedAs").is_none(), "{body}");
    assert_eq!(
        tree.read("prices/AAPL.prices"),
        "P 2026-06-01 AAPL $220.00\nP 2026-06-30 AAPL $228.00\n"
    );
    assert!(
        tree.read("prices/MSFT.prices")
            .ends_with("\nP 2026-06-30 MSFT $410.00\n")
    );
    assert_eq!(tree.read("main.journal"), main, "already included");
}

/// Two files hold AAPL's prices: the one with the NEWEST date gets the next
/// one, whichever holds more. MSFT keeps its own file. One press writes both.
#[tokio::test]
async fn each_symbol_goes_to_the_file_with_its_newest_price() {
    let main = "\
include old.journal
include recent.journal

2026-01-05 buy
    assets:broker    10 AAPL @ $200.00
    assets:broker    2 MSFT @ $400.00
    assets:cash
";
    let old = "\
P 2026-01-01 AAPL $190.00
P 2026-02-01 AAPL $195.00
P 2026-03-01 AAPL $200.00
P 2026-06-01 MSFT $405.00
";
    let recent = "P 2026-05-01 AAPL $215.00\n";
    let tree = Tree::with_files(
        main,
        &[("old.journal", old), ("recent.journal", recent)],
        FakeFeed::new([
            ("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2))),
            ("MSFT", FakeQuote::Price("2026-06-30", dec(41000, 2))),
        ]),
    );
    let (_, status) = get(&tree, "/api/prices/status").await;
    assert_eq!(
        status["routes"],
        json!([
            {"symbol": "AAPL", "journalId": "recent.journal", "create": false},
            {"symbol": "MSFT", "journalId": "old.journal", "create": false},
        ])
    );
    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("recent.journal"),
        format!("{recent}P 2026-06-30 AAPL $228.00\n")
    );
    assert_eq!(
        tree.read("old.journal"),
        format!("{old}P 2026-06-30 MSFT $410.00\n")
    );
    assert_eq!(
        body["files"].as_array().map(Vec::len),
        Some(2),
        "both files, as they are now: {body}"
    );
    assert!(!tree.path("prices").exists());
}

/// No `prices/` layout, and a symbol with no prices of its own: it goes to
/// the file the update names, else to the file holding the most prices.
#[tokio::test]
async fn a_symbol_with_no_prices_goes_to_the_named_file_else_the_default() {
    let main = "\
include history.journal
include other.journal

2026-01-05 buy
    assets:broker    10 AAPL @ $200.00
    assets:broker    2 MSFT @ $400.00
    assets:cash
";
    let history = "P 2026-06-01 AAPL $220.00\n";
    let feed = || {
        FakeFeed::new([
            ("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2))),
            ("MSFT", FakeQuote::Price("2026-06-30", dec(41000, 2))),
        ])
    };
    let files = [("history.journal", history), ("other.journal", "; other\n")];

    let named = Tree::with_files(main, &files, feed());
    let (code, body) = post_json(
        &named,
        "/api/prices/update",
        json!({"journalId": "other.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        named.read("other.journal"),
        "; other\nP 2026-06-30 MSFT $410.00\n"
    );
    assert_eq!(
        named.read("history.journal"),
        format!("{history}P 2026-06-30 AAPL $228.00\n"),
        "AAPL keeps its own file whatever is named"
    );

    let default = Tree::with_files(main, &files, feed());
    let (code, body) = post_json(&default, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        default.read("history.journal"),
        format!("{history}P 2026-06-30 AAPL $228.00\nP 2026-06-30 MSFT $410.00\n")
    );
    assert_eq!(default.read("other.journal"), "; other\n");
    assert!(!default.path("prices").exists());
}

/// A symbol that is not a safe file name gets one; two symbols that map to
/// the same name get distinct files.
#[tokio::test]
async fn an_unsafe_symbol_gets_a_safe_file_name_and_a_clash_gets_a_number() {
    let main = "\
2026-01-05 buy
    assets:broker    5 \"BRK'B\" @ $400.00
    assets:broker    5 \"BRK_B\" @ $10.00
    assets:cash
";
    let tree = Tree::with(
        main,
        FakeFeed::new([
            ("BRK'B", FakeQuote::Price("2026-06-30", dec(45000, 2))),
            ("BRK_B", FakeQuote::Price("2026-06-30", dec(1100, 2))),
        ]),
    );
    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        result_for(&body, "BRK'B")["journalId"],
        json!("prices/BRK_B.prices")
    );
    assert_eq!(
        result_for(&body, "BRK_B")["journalId"],
        json!("prices/BRK_B-2.prices")
    );
    // `'` is a commodity character to hledger, though not to a file name.
    assert!(
        tree.read("prices/BRK_B.prices")
            .ends_with("P 2026-06-30 BRK'B $450.00\n")
    );
    assert!(
        tree.read("prices/BRK_B-2.prices")
            .ends_with("P 2026-06-30 BRK_B $11.00\n")
    );
    // And both land where the next press looks for them.
    let (_, again) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(result_for(&again, "BRK'B")["outcome"], json!("duplicate"));
    assert_eq!(result_for(&again, "BRK_B")["outcome"], json!("duplicate"));
}

/// `prices/` already holds files the journal does not read, or `prices` is a
/// file: Ledgeline never includes or writes into it. The update falls back to
/// a file the journal already reads, and the other file is never touched.
#[tokio::test]
async fn a_prices_directory_the_journal_does_not_read_is_never_written_into() {
    for (name, contents) in [
        ("prices/AAPL.prices", "; someone else's notes\n"),
        ("prices", "; not a directory\n"),
    ] {
        let tree = Tree::with(JOURNAL, aapl_feed());
        if let Some(parent) = tree.path(name).parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(tree.path(name), contents).expect("write");

        let (_, status) = get(&tree, "/api/prices/status").await;
        assert_eq!(
            status["routes"],
            json!([{"symbol": "AAPL", "journalId": "main.journal", "create": false}]),
            "{name}"
        );
        let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
        assert_eq!(code, StatusCode::OK, "{name}: {body}");
        assert_eq!(tree.read(name), contents, "{name} untouched");
        assert!(body.get("includedAs").is_none(), "{name}: {body}");
        assert!(
            tree.read("main.journal")
                .ends_with("P 2026-06-30 AAPL $228.00\n")
        );
    }
}

/// A file changes on disk while prices are being fetched: `409`, and NOTHING
/// is written anywhere — not the other file's line, not a new `prices/` file.
#[tokio::test]
async fn a_file_changed_mid_fetch_is_a_conflict_and_nothing_is_written() {
    let main = "\
include a.journal
include b.journal
include prices/*.prices

2026-01-05 buy
    assets:broker    10 AAPL @ $200.00
    assets:broker    2 MSFT @ $400.00
    assets:broker    3 NVDA @ $100.00
    assets:broker    1 VTI @ $250.00
    assets:cash
";
    let a = "P 2026-06-01 AAPL $220.00\n";
    let b = "P 2026-06-01 MSFT $405.00\n";
    let vti = "P 2026-06-01 VTI $255.00\n";
    let root: Arc<std::sync::OnceLock<PathBuf>> = Arc::default();
    let edited = Arc::clone(&root);
    let tree = Tree::with_files(
        main,
        &[
            ("a.journal", a),
            ("b.journal", b),
            ("prices/VTI.prices", vti),
        ],
        FakeFeed::new([
            ("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2))),
            ("MSFT", FakeQuote::Price("2026-06-30", dec(41000, 2))),
            ("NVDA", FakeQuote::Price("2026-06-30", dec(12000, 2))),
            ("VTI", FakeQuote::Price("2026-06-30", dec(26000, 2))),
        ])
        .during_fetch(move |ticker| {
            if ticker == "MSFT"
                && let Some(root) = edited.get()
            {
                std::fs::write(root.join("b.journal"), "; edited meanwhile\n").expect("edit");
            }
        }),
    );
    root.set(tree.path("")).expect("set once");

    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert_eq!(tree.read("a.journal"), a);
    assert_eq!(tree.read("b.journal"), "; edited meanwhile\n");
    assert_eq!(tree.read("prices/VTI.prices"), vti);
    assert!(
        !tree.path("prices/NVDA.prices").exists(),
        "no new file left"
    );
    assert_eq!(tree.read("main.journal"), main);
}

// ---------------------------------------------------------------------------
// Updating
// ---------------------------------------------------------------------------

/// The whole happy path: fetch, format in the journal's own style, append.
#[tokio::test]
async fn an_update_appends_a_fetched_price_in_the_journals_own_style() {
    let tree = Tree::held_with_prices_journal();

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["files"],
        json!([{"journalId": "prices.journal", "label": "prices.journal", "writable": true, "priceCount": 1}])
    );

    let result = result_for(&body, "AAPL");
    assert_eq!(result["outcome"], json!("updated"));
    assert_eq!(result["date"], json!("2026-06-30"));
    assert_eq!(result["journalId"], json!("prices.journal"));

    assert_eq!(
        tree.read("prices.journal"),
        format!("{PRICES_HEADER}P 2026-06-30 AAPL $228.00\n")
    );
}

/// A quote source that round-trips through `f64` (the real Yahoo client does)
/// routinely answers with a binary-float artifact instead of a clean price —
/// this journal's own established `$` style (two decimals, from the `$200.00`
/// cost in `JOURNAL`) is what an update must round a fetched quote DOWN to,
/// not the noise Yahoo's JSON happened to carry.
#[tokio::test]
async fn an_update_rounds_a_fetched_price_to_the_journals_own_precision() {
    let tree = Tree::with_prices_journal(
        JOURNAL,
        FakeFeed::new([(
            "AAPL",
            FakeQuote::Price("2026-06-30", dec(3_668_500_061_035, 10)),
        )]),
    );

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "AAPL")["outcome"], json!("updated"));

    let written = tree.read("prices.journal");
    assert!(
        written.ends_with("P 2026-06-30 AAPL $366.85\n"),
        "expected a clean two-decimal price, got: {written}"
    );
}

/// A price already on record for the fetched date is a no-op, not a second
/// line — running the button twice in a row must not grow the file.
#[tokio::test]
async fn an_update_skips_a_symbol_already_priced_for_that_date() {
    let tree = Tree::held_with_prices_journal();
    std::fs::write(
        tree.path("prices.journal"),
        "; Market prices.\nP 2026-06-30 AAPL $220.00\n",
    )
    .expect("seed an existing price");

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = result_for(&body, "AAPL");
    assert_eq!(result["outcome"], json!("duplicate"));
    assert_eq!(
        tree.read("prices.journal"),
        "; Market prices.\nP 2026-06-30 AAPL $220.00\n",
        "a duplicate must write nothing"
    );
}

/// Yahoo has nothing for this ticker: reported, not treated as an error.
#[tokio::test]
async fn an_update_reports_not_found_without_failing_the_request() {
    let tree = Tree::with_prices_journal(JOURNAL, FakeFeed::new([("AAPL", FakeQuote::NotFound)]));

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "AAPL")["outcome"], json!("not-found"));
    assert_eq!(
        tree.read("prices.journal"),
        PRICES_HEADER,
        "nothing to append means nothing written"
    );
}

/// The fetch itself failed: reported as `fetch-error`, and nothing else about
/// the request fails because of it.
#[tokio::test]
async fn an_update_reports_a_fetch_error_without_failing_the_request() {
    let tree = Tree::with_prices_journal(JOURNAL, FakeFeed::new([("AAPL", FakeQuote::Error)]));

    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "AAPL")["outcome"], json!("fetch-error"));
}

/// An unknown `journalId` is a `404`, and nothing on disk moves.
#[tokio::test]
async fn an_update_against_an_unknown_journal_id_is_not_found() {
    let tree = Tree::held();
    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "nope.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---------------------------------------------------------------------------
// Access control
// ---------------------------------------------------------------------------

/// Both routes sit above the token guard. The update writes to the user's
/// journal directory, so this is the test that fails rather than shipping if
/// anyone moves it below it.
#[tokio::test]
async fn every_prices_route_requires_the_token() {
    const PORT: u16 = 5099;
    const HOST: &str = "127.0.0.1:5099";
    let tree = Tree::held();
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
                .body(Body::from(r#"{"journalId":"main.journal"}"#))
                .expect("request builds");
            router_with_security(state, security)
                .oneshot(request)
                .await
                .expect("router responds")
        }
    };

    for (method, uri) in [
        ("GET", "/api/prices/status"),
        ("POST", "/api/prices/update"),
    ] {
        let response = probe(method, uri, None).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with no token"
        );
        let response = probe(method, uri, Some("Bearer wrong-token")).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {uri} with the wrong token"
        );
    }
}

// ---------------------------------------------------------------------------
// Automatic updates
// ---------------------------------------------------------------------------

/// Unix seconds for `date` at `hh:00` UTC.
fn unix_at(date: &str, hour: i64) -> i64 {
    let days = ledgeline_core::reports::periods::days_from_iso(date);
    days * 86_400 + hour * 3_600
}

/// Friday 2026-11-13, 22:00 UTC: past the 21:30 cutoff, so the latest
/// completed close is that day's.
fn friday_evening() -> i64 {
    unix_at("2026-11-13", 22)
}

/// AAPL bought on 2026-09-01 and VTI on 2026-10-20, both still held, with
/// their prices in `prices.journal`.
const AUTO_MAIN: &str = "\
commodity 1.0000 AAPL
commodity 1.0000 VTI

include prices.journal

2026-09-01 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:cash

2026-10-20 buy total market
    assets:broker    5 VTI @ $300.00
    assets:cash
";

/// AAPL is priced in the week of 10-26 (Friday 10-30) only; VTI in the week of
/// 11-02 (Wednesday 11-04) only. Neither has Friday 11-13's close.
const AUTO_PRICES: &str = "\
; Market prices.

P 2026-10-30 AAPL $250.00
P 2026-11-04 VTI $310.00
";

/// The setting, on for this ledger with a two-week backfill.
const AUTO_ON: &str = "[ui]\nautoPrices = true\nautoPricesWeeks = 2\n";

fn auto_tree(feed: FakeFeed) -> Tree {
    Tree::with_files(
        AUTO_MAIN,
        &[("prices.journal", AUTO_PRICES), ("ledgeline.toml", AUTO_ON)],
        feed,
    )
}

fn auto_feed() -> FakeFeed {
    FakeFeed::with_history([
        (
            "AAPL",
            FakeHistory::Closes(vec![
                ("2026-10-30", dec(25000, 2)),
                ("2026-11-05", dec(25500, 2)),
                ("2026-11-06", dec(25600, 2)),
                ("2026-11-12", dec(26000, 2)),
                ("2026-11-13", dec(26100, 2)),
            ]),
        ),
        (
            "VTI",
            FakeHistory::Closes(vec![
                ("2026-10-29", dec(30500, 2)),
                ("2026-10-30", dec(30600, 2)),
                ("2026-11-04", dec(31000, 2)),
                ("2026-11-13", dec(31500, 2)),
            ]),
        ),
    ])
}

/// Other books opened while the closes are being fetched never get the first
/// books' prices, even when both hold the same security.
#[tokio::test]
async fn an_auto_run_writes_nothing_once_other_books_are_open() {
    let other = TempDir::new().expect("temp dir");
    std::fs::write(other.path().join("main.journal"), AUTO_MAIN).expect("write main");
    std::fs::write(other.path().join("prices.journal"), AUTO_PRICES).expect("write prices");
    let app: Arc<std::sync::OnceLock<AppState>> = Arc::default();
    let opened = Arc::clone(&app);
    let next = other.path().join("main.journal");
    let tree = auto_tree(auto_feed().during_fetch(move |_| {
        if let Some(state) = opened.get() {
            state.rebind_editor(&next).expect("the other books open");
        }
    }));
    assert!(app.set(tree.state.clone()).is_ok());

    tree.state.run_auto_prices_once(friday_evening()).await;
    assert!(tree.requests() > 0, "the run did fetch");
    assert_eq!(
        std::fs::read_to_string(other.path().join("prices.journal")).expect("read"),
        AUTO_PRICES
    );
    assert_eq!(tree.read("prices.journal"), AUTO_PRICES);
}

/// The whole tick: each symbol's missing weeks and the latest close, one
/// request per symbol, inserted among the existing lines in date order —
/// and the status route says so.
#[tokio::test]
async fn an_auto_run_backfills_missing_weeks_and_the_latest_close_in_date_order() {
    let tree = auto_tree(auto_feed());
    tree.state.run_auto_prices_once(friday_evening()).await;

    assert_eq!(tree.requests(), 2, "one request per symbol");
    assert_eq!(
        tree.read("prices.journal"),
        "\
; Market prices.

P 2026-10-30 AAPL $250.00
P 2026-10-30 VTI $306.00
P 2026-11-04 VTI $310.00
P 2026-11-06 AAPL $256.00
P 2026-11-13 AAPL $261.00
P 2026-11-13 VTI $315.00
"
    );
    assert_eq!(
        tree.read("main.journal"),
        AUTO_MAIN,
        "the root is untouched"
    );

    let (status, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["auto"]["enabled"], json!(true));
    assert_eq!(body["auto"]["lastOutcome"], json!("updated"));
    assert_eq!(body["auto"]["lastAdded"], json!(4));
    assert_eq!(body["auto"]["lastRun"], json!(friday_evening()));
    assert_eq!(body["auto"]["backoffUntil"], Value::Null);

    // An hour later the LOCAL check finds nothing missing: no request.
    tree.state
        .run_auto_prices_once(friday_evening() + 3_600)
        .await;
    assert_eq!(tree.requests(), 2, "an up-to-date journal makes no request");
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("up-to-date"));
}

/// A holiday (or a delisted ticker): the feed only has an older close the
/// journal already holds. Nothing is written, and the symbol is not asked
/// about again until the target date moves.
#[tokio::test]
async fn an_auto_run_asks_about_a_holiday_once() {
    let feed = FakeFeed::with_history([
        (
            "AAPL",
            FakeHistory::Closes(vec![("2026-11-05", dec(25500, 2))]),
        ),
        ("VTI", FakeHistory::Closes(vec![])),
    ]);
    let tree = auto_tree(feed);
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 2);
    let after_first = tree.read("prices.journal");
    assert!(
        after_first.contains("P 2026-11-05 AAPL $255.00"),
        "{after_first}"
    );

    tree.state
        .run_auto_prices_once(friday_evening() + 3_600)
        .await;
    assert_eq!(tree.requests(), 2, "memoised: not asked again today");
    assert_eq!(tree.read("prices.journal"), after_first);
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("up-to-date"));
}

/// Off unless asked for: with no setting, a tick reads nothing from the
/// network and writes nothing.
#[tokio::test]
async fn auto_prices_are_off_by_default() {
    let tree = Tree::with_files(AUTO_MAIN, &[("prices.journal", AUTO_PRICES)], auto_feed());
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 0);
    assert_eq!(tree.read("prices.journal"), AUTO_PRICES);
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["enabled"], json!(false));
    assert_eq!(body["auto"]["lastOutcome"], Value::Null);
}

/// No file holds a price yet: the updater never chooses one (or creates the
/// `prices/` layout) on the user's behalf.
#[tokio::test]
async fn an_auto_run_never_creates_a_prices_file() {
    let tree = Tree::with_files(JOURNAL, &[("ledgeline.toml", AUTO_ON)], auto_feed());
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 0);
    assert!(!tree.path("prices").exists());
    assert!(!tree.path("prices.journal").exists());
    assert_eq!(tree.read("main.journal"), JOURNAL);
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("no-prices-file"));
}

/// Inside a `prices/` layout the user already includes, a newly bought
/// symbol gets its own file from the updater too — and the main journal,
/// which already reads it, is left alone.
#[tokio::test]
async fn an_auto_run_gives_a_newly_held_symbol_its_own_file_in_an_included_prices_directory() {
    let main = "\
include prices/*.prices

2026-09-01 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:cash

2026-11-10 buy microsoft
    assets:broker    2 MSFT @ $400.00
    assets:cash
";
    let aapl = "P 2026-10-30 AAPL $250.00\nP 2026-11-06 AAPL $256.00\nP 2026-11-13 AAPL $261.00\n";
    let tree = Tree::with_files(
        main,
        &[("prices/AAPL.prices", aapl), ("ledgeline.toml", AUTO_ON)],
        FakeFeed::with_history([(
            "MSFT",
            FakeHistory::Closes(vec![
                ("2026-10-30", dec(40000, 2)),
                ("2026-11-06", dec(40500, 2)),
                ("2026-11-13", dec(41000, 2)),
            ]),
        )]),
    );
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 1, "AAPL already has everything");
    let written = tree.read("prices/MSFT.prices");
    assert!(
        written.starts_with("; Market prices for MSFT,"),
        "{written}"
    );
    assert!(
        written.ends_with(
            "\nP 2026-10-30 MSFT $400.00\nP 2026-11-06 MSFT $405.00\nP 2026-11-13 MSFT $410.00\n"
        ),
        "{written}"
    );
    assert_eq!(tree.read("prices/AAPL.prices"), aapl);
    assert_eq!(tree.read("main.journal"), main);
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("updated"));
}

/// A position sold since still gets the backfill week it was held in, in the
/// file its own prices are in — not the file holding the most prices.
#[tokio::test]
async fn an_auto_run_backfills_a_sold_position_into_its_own_file() {
    let main = "\
include prices.journal
include old.journal

2026-09-01 buy
    assets:broker    10 AAPL @ $200.00
    assets:broker    5 VTI @ $300.00
    assets:cash

2026-11-04 sell apple
    assets:broker    -10 AAPL @ $255.00
    assets:cash
";
    let prices = "P 2026-10-30 VTI $305.00\nP 2026-11-06 VTI $310.00\nP 2026-11-13 VTI $315.00\n";
    let old = "P 2026-10-30 AAPL $250.00\n";
    let tree = Tree::with_files(
        main,
        &[
            ("prices.journal", prices),
            ("old.journal", old),
            ("ledgeline.toml", AUTO_ON),
        ],
        FakeFeed::with_history([(
            "AAPL",
            FakeHistory::Closes(vec![
                ("2026-11-05", dec(25500, 2)),
                ("2026-11-06", dec(25600, 2)),
            ]),
        )]),
    );
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 1, "VTI is covered");
    assert_eq!(
        tree.read("old.journal"),
        format!("{old}P 2026-11-06 AAPL $256.00\n")
    );
    assert_eq!(tree.read("prices.journal"), prices);
}

/// A rate limit stops the run and backs off for an hour: the next tick
/// within that hour makes no request at all.
#[tokio::test]
async fn a_rate_limit_backs_auto_runs_off() {
    let feed = FakeFeed::with_history([
        ("AAPL", FakeHistory::RateLimited),
        ("VTI", FakeHistory::RateLimited),
    ]);
    let tree = auto_tree(feed);
    let now = friday_evening();
    tree.state.run_auto_prices_once(now).await;
    let asked = tree.requests();
    assert!(
        (1..=2).contains(&asked),
        "stopped at the limit: {asked} requests"
    );
    assert_eq!(tree.read("prices.journal"), AUTO_PRICES);
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("rate-limited"));
    assert_eq!(body["auto"]["backoffUntil"], json!(now + 3_600));

    tree.state.run_auto_prices_once(now + 1_800).await;
    assert_eq!(tree.requests(), asked, "backing off: no request");
}

// ---------------------------------------------------------------------------
// Crypto: ticker resolution and the collision guard
// ---------------------------------------------------------------------------

/// A bitcoin position, tagged or not, in a ledger whose base is `base`.
fn coin_journal(commodity: &str, base: &str) -> String {
    format!(
        "\
{commodity}

2026-01-05 buy bitcoin
    assets:crypto    0.50000000 BTC @ {base}60000.00
    assets:cash
"
    )
}

/// `commodity BTC ; type: crypto` is asked for as `BTC-USD` with no `yahoo:`
/// tag, and the coin's reply is written as BTC's price.
#[tokio::test]
async fn a_coin_tagged_commodity_is_fetched_as_its_dollar_pair() {
    let tree =
        Tree::with_prices_journal(
            &coin_journal("commodity 1.00000000 BTC  ; type: crypto", "$"),
            FakeFeed::new([("BTC-USD", FakeQuote::Price("2026-11-26", dec(6_165_601, 2)))])
                .instrument("BTC-USD", "CRYPTOCURRENCY", "Bitcoin USD"),
        );
    let (_, status) = get(&tree, "/api/prices/status").await;
    assert_eq!(
        status["symbols"],
        json!([{"symbol": "BTC", "yahooTicker": "BTC-USD"}])
    );
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let result = result_for(&body, "BTC");
    assert_eq!(result["outcome"], json!("updated"), "{body}");
    assert_eq!(result["name"], json!("Bitcoin USD"));
    assert!(result.get("warning").is_none(), "{body}");
    assert!(
        tree.read("prices.journal")
            .ends_with("P 2026-11-26 BTC $61656.01\n")
    );
}

/// A `€` ledger asks for Yahoo's native euro pair, not the dollar one.
#[tokio::test]
async fn a_euro_ledger_asks_for_the_euro_pair() {
    // A euro ledger prices its holdings in euros; with no price at all the
    // engine's base falls back to `$`.
    let journal = format!(
        "{}\nP 2026-06-01 BTC €50000.00\n",
        coin_journal("commodity 1.00000000 BTC  ; type: crypto", "€")
    );
    let tree = Tree::with(&journal, FakeFeed::new([]));
    let (_, status) = get(&tree, "/api/prices/status").await;
    assert_eq!(status["quoteCommodity"], json!("€"));
    assert_eq!(
        status["symbols"],
        json!([{"symbol": "BTC", "yahooTicker": "BTC-EUR"}])
    );
}

/// An untagged `BTC` is still looked up as `BTC` — it may really be the
/// Grayscale ETF — and the ETF's price is written, but the result names what
/// was priced and how to say "the coin".
#[tokio::test]
async fn an_untagged_coin_symbol_priced_as_an_etf_is_written_and_warned() {
    let tree = Tree::with_prices_journal(
        &coin_journal("commodity 1.00000000 BTC", "$"),
        FakeFeed::new([("BTC", FakeQuote::Price("2026-11-26", dec(2659, 2)))]).instrument(
            "BTC",
            "ETF",
            "Grayscale Bitcoin Mini Trust ETF",
        ),
    );
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let result = result_for(&body, "BTC");
    assert_eq!(result["outcome"], json!("updated"));
    assert_eq!(result["yahooTicker"], json!("BTC"));
    let warning = result["warning"].as_str().expect("a warning");
    assert!(
        warning.contains("BTC priced as Grayscale Bitcoin Mini Trust ETF (NYSEArca)"),
        "{warning}"
    );
    assert!(
        warning.contains("type: crypto or yahoo: BTC-USD"),
        "{warning}"
    );
    assert!(
        tree.read("prices.journal")
            .ends_with("P 2026-11-26 BTC $26.59\n")
    );

    // The Holdings page says the same, beside the engine's own warnings.
    let (_, holdings) = get(&tree, "/api/holdings").await;
    let warnings = holdings["warnings"].as_array().expect("warnings");
    assert!(
        warnings
            .iter()
            .any(|w| w["kind"] == json!("ticker-mismatch")
                && w["symbol"] == json!("BTC")
                && w["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("Grayscale"))),
        "{holdings}"
    );
}

/// A coin-tagged commodity whose ticker answers with an ETF is refused:
/// nothing is written, and the result says why.
#[tokio::test]
async fn a_coin_tagged_commodity_answered_by_an_etf_is_refused() {
    let tree = Tree::with_prices_journal(
        &coin_journal("commodity 1.00000000 BTC  ; type: crypto, yahoo: BTC", "$"),
        FakeFeed::new([("BTC", FakeQuote::Price("2026-11-26", dec(2659, 2)))]).instrument(
            "BTC",
            "ETF",
            "Grayscale Bitcoin Mini Trust ETF",
        ),
    );
    let before = tree.read("prices.journal");
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let result = result_for(&body, "BTC");
    assert_eq!(result["outcome"], json!("refused"), "{body}");
    assert!(result.get("price").is_none());
    assert!(
        result["warning"]
            .as_str()
            .is_some_and(|w| w.contains("not a coin") && w.contains("yahoo: BTC-USD")),
        "{body}"
    );
    assert_eq!(tree.read("prices.journal"), before, "nothing written");
}

/// The automatic updater goes through the same guard.
#[tokio::test]
async fn an_auto_run_refuses_a_coin_tagged_commodity_answered_by_an_etf() {
    let main = "\
commodity 1.00000000 BTC  ; type: crypto, yahoo: BTC

include prices.journal

2026-09-01 buy bitcoin
    assets:crypto    0.50000000 BTC @ $60000.00
    assets:cash
";
    let tree = Tree::with_files(
        main,
        &[
            ("prices.journal", "P 2026-10-30 BTC $70000.00\n"),
            ("ledgeline.toml", AUTO_ON),
        ],
        FakeFeed::with_history([(
            "BTC",
            FakeHistory::Closes(vec![("2026-11-13", dec(2659, 2))]),
        )])
        .instrument("BTC", "ETF", "Grayscale Bitcoin Mini Trust ETF"),
    );
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 1);
    assert_eq!(
        tree.read("prices.journal"),
        "P 2026-10-30 BTC $70000.00\n",
        "the ETF's price never lands on the coin"
    );
}

/// A stablecoin's price keeps its significant digits instead of
/// being rounded to the dollar's two decimals (`$1.00`).
#[tokio::test]
async fn a_stablecoins_price_keeps_its_significant_digits() {
    let journal = "\
commodity 1.00 USDT  ; type: crypto

2026-01-05 buy tether
    assets:crypto    100.00 USDT @ $1.00
    assets:cash
";
    let tree = Tree::with_prices_journal(
        journal,
        FakeFeed::new([(
            "USDT-USD",
            FakeQuote::Price("2026-11-26", dec(9_987_400_162_086_487, 16)),
        )]),
    );
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let written = tree.read("prices.journal");
    assert!(
        written.ends_with("P 2026-11-26 USDT $0.99874\n"),
        "{written}"
    );
}

/// On a Sunday a coin gets Saturday's close while a stock in
/// the same run still targets Friday's, which it already has.
#[tokio::test]
async fn an_auto_run_on_a_sunday_records_a_coins_saturday_close() {
    let main = "\
commodity 1.00000000 BTC  ; type: crypto

include prices.journal

2026-09-01 buy
    assets:crypto    0.50000000 BTC @ $60000.00
    assets:broker    10 AAPL @ $200.00
    assets:cash
";
    let prices = "\
P 2026-11-06 AAPL $255.00
P 2026-11-06 BTC $70000.00
P 2026-11-13 AAPL $261.00
P 2026-11-13 BTC $71000.00
";
    let tree = Tree::with_files(
        main,
        &[
            ("prices.journal", prices),
            (
                "ledgeline.toml",
                "[ui]\nautoPrices = true\nautoPricesWeeks = 0\n",
            ),
        ],
        FakeFeed::with_history([
            (
                "BTC-USD",
                FakeHistory::Closes(vec![
                    ("2026-11-13", dec(7_100_000, 2)),
                    ("2026-11-14", dec(7_200_000, 2)),
                ]),
            ),
            (
                "AAPL",
                FakeHistory::Closes(vec![("2026-11-13", dec(26100, 2))]),
            ),
        ]),
    );
    tree.state
        .run_auto_prices_once(unix_at("2026-11-15", 12))
        .await;
    assert_eq!(tree.requests(), 1, "only the coin is missing anything");
    assert_eq!(
        tree.read("prices.journal"),
        format!("{prices}P 2026-11-14 BTC $72000.00\n")
    );
}

/// A symbol with digits in it is written quoted, as hledger requires, and
/// its `yahoo:` tag is read off the quoted `commodity` directive.
#[tokio::test]
async fn a_symbol_with_digits_is_written_quoted() {
    let journal = r#"commodity 1. "PEPE24478"  ; type: crypto, yahoo: PEPE24478-USD

2026-01-05 buy pepe
    assets:crypto    25000000 "PEPE24478" @ $0.000004
    assets:cash      $-100.00
"#;
    let tree = Tree::with_prices_journal(
        journal,
        FakeFeed::new([(
            "PEPE24478-USD",
            FakeQuote::Price("2026-11-26", dec(3_590_000_005_715_410, 21)),
        )]),
    );
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "PEPE24478")["outcome"], json!("updated"));
    let written = tree.read("prices.journal");
    assert!(
        written.ends_with("P 2026-11-26 \"PEPE24478\" $0.00000359\n"),
        "{written}"
    );
    // And a second press dedupes against the quoted line.
    let (_, again) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(
        result_for(&again, "PEPE24478")["outcome"],
        json!("duplicate")
    );
}

// ---------------------------------------------------------------------------
// Quote currencies
// ---------------------------------------------------------------------------

/// Rupee books that also keep dollars and euros, holding a US, a German and
/// an Indian stock. Most prices are in rupees, so the Holdings base is `₹`.
const RUPEE_BOOKS: &str = "\
commodity ₹1,000.00
commodity $1,000.00
commodity €1,000.00
commodity 1,000. AAPL
commodity 1,000. SAP
commodity 1,000. INFY

account assets:bank:hdfc   ; type: C
account assets:bank:chase  ; type: C
account assets:cash:eur    ; type: C
account assets:broker      ; type: A
account equity:opening     ; type: E

include prices.journal

2026-01-02 opening
    assets:bank:hdfc     ₹500,000.00
    assets:bank:chase      $5,000.00
    assets:cash:eur        €1,000.00
    equity:opening

2026-01-05 buy apple
    assets:broker        10 AAPL @ $185.00
    assets:bank:chase

2026-01-06 buy sap
    assets:broker        2 SAP @ €170.00
    assets:cash:eur

2026-01-07 buy infosys
    assets:broker        5 INFY @ ₹1,500.00
    assets:bank:hdfc
";

const RUPEE_PRICES: &str = "\
; Market prices.

P 2026-01-01 $ ₹83.00
P 2026-01-01 € ₹90.00
P 2026-01-07 INFY ₹1,500.00
";

/// Each close goes in the books' own commodity for the currency Yahoo quoted
/// it in. Before, all three were written in the base: AAPL's $210 as ₹210.
#[tokio::test]
async fn each_price_is_written_in_the_books_commodity_for_its_currency() {
    let feed = FakeFeed::new([
        ("AAPL", FakeQuote::Price("2026-06-30", dec(21000, 2))),
        ("SAP", FakeQuote::Price("2026-06-30", dec(18000, 2))),
        ("INFY", FakeQuote::Price("2026-06-30", dec(160_000, 2))),
    ])
    .currency("AAPL", "USD")
    .currency("SAP", "EUR")
    .currency("INFY", "INR");
    let tree = Tree::with_files(RUPEE_BOOKS, &[("prices.journal", RUPEE_PRICES)], feed);
    let (_, status) = get(&tree, "/api/prices/status").await;
    assert_eq!(status["quoteCommodity"], json!("₹"));

    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("prices.journal"),
        format!(
            "{RUPEE_PRICES}P 2026-06-30 AAPL $210.00\nP 2026-06-30 INFY ₹1600.00\n\
             P 2026-06-30 SAP €180.00\n"
        )
    );
    for (symbol, commodity) in [("AAPL", "$"), ("SAP", "€"), ("INFY", "₹")] {
        let result = result_for(&body, symbol);
        assert_eq!(result["outcome"], json!("updated"), "{result}");
        assert_eq!(result["commodity"], json!(commodity), "{result}");
        assert!(result.get("warning").is_none(), "{result}");
    }
}

/// A currency the books have no commodity for is written as its ISO code,
/// and the result says why.
#[tokio::test]
async fn a_currency_the_books_dont_use_is_written_as_its_code_and_warned() {
    let journal = "\
commodity 1.0000 SAP  ; yahoo: SAP.DE

2026-01-05 buy sap
    assets:broker    2 SAP @ $190.00
    assets:cash
";
    let feed = FakeFeed::new([("SAP.DE", FakeQuote::Price("2026-06-30", dec(18000, 2)))])
        .currency("SAP.DE", "EUR");
    let tree = Tree::with_prices_journal(journal, feed);
    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("prices.journal"),
        format!("{PRICES_HEADER}P 2026-06-30 SAP 180.00 EUR\n")
    );
    let result = result_for(&body, "SAP");
    assert_eq!(result["commodity"], json!("EUR"), "{result}");
    let warning = result["warning"].as_str().expect("a warning");
    assert!(warning.contains("SAP's price is in EUR"), "{warning}");
    assert!(warning.contains("currency: EUR"), "{warning}");
}

/// London quotes in pence: a close of 7,100.50p is £71.005.
#[tokio::test]
async fn a_close_in_pence_is_written_in_pounds() {
    let journal = "\
commodity £1,000.00
commodity 1.0000 VOD  ; yahoo: VOD.L

P 2026-01-05 VOD £0.70

2026-01-05 buy vodafone
    assets:broker    1000 VOD @ £0.70
    assets:cash
";
    let feed = FakeFeed::new([("VOD.L", FakeQuote::Price("2026-06-30", dec(710_050, 2)))])
        .currency("VOD.L", "GBp");
    let tree = Tree::with(journal, feed);
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        tree.read("main.journal")
            .contains("P 2026-06-30 VOD £71.005\n"),
        "{}",
        tree.read("main.journal")
    );
    assert_eq!(result_for(&body, "VOD")["commodity"], json!("£"));
}

/// Pound books holding a dollar stock and a coin. A reply that doesn't say
/// its currency is not recorded as pounds (`P … AAPL £228.00` would value
/// the shares at £2,280), and the summary says why. The coin was asked for
/// as its pound pair, `BTC-GBP`, so its reply is in pounds whatever it says.
#[tokio::test]
async fn a_price_whose_currency_yahoo_leaves_out_is_not_guessed() {
    let books = "\
commodity £1,000.00
commodity 1.0000 AAPL
commodity 1.00000000 BTC  ; type: crypto

2026-01-02 opening
    assets:bank      £9,000.00
    equity:opening

2026-01-05 buy apple
    assets:broker    10 AAPL @ £160.00
    assets:bank

2026-01-06 buy bitcoin
    assets:crypto    0.10000000 BTC @ £40,000.00
    assets:bank
";
    let feed = FakeFeed::new([
        ("AAPL", FakeQuote::Price("2026-06-30", dec(22800, 2))),
        ("BTC-GBP", FakeQuote::Price("2026-06-30", dec(5_000_000, 2))),
    ])
    .no_currency("AAPL")
    .no_currency("BTC-GBP");
    let tree = Tree::with_prices_journal(books, feed);
    let (code, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let apple = result_for(&body, "AAPL");
    assert_eq!(apple["outcome"], json!("refused"), "{apple}");
    let why = apple["warning"].as_str().expect("why");
    assert!(
        why.contains("didn't say which currency AAPL is priced in") && why.contains("in £"),
        "{why}"
    );
    let coin = result_for(&body, "BTC");
    assert_eq!(coin["outcome"], json!("updated"), "{coin}");
    assert_eq!(coin["commodity"], json!("£"), "{coin}");
    assert_eq!(
        tree.read("prices.journal"),
        format!("{PRICES_HEADER}P 2026-06-30 BTC £50000.00\n")
    );
}

/// Books kept in `¥` keep their yen prices in `¥`, with no note: an untagged
/// `¥` takes a close in yen or yuan.
#[tokio::test]
async fn a_yen_book_keeps_its_prices_in_yen() {
    let journal = "\
commodity ¥1,000.
commodity 1. TOYOTA  ; yahoo: 7203.T

P 2026-01-05 TOYOTA ¥2,500

2026-01-05 buy toyota
    assets:broker    100 TOYOTA @ ¥2,500
    assets:cash
";
    let feed = FakeFeed::new([("7203.T", FakeQuote::Price("2026-06-30", dec(261_200, 2)))])
        .currency("7203.T", "JPY");
    let tree = Tree::with(journal, feed);
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = result_for(&body, "TOYOTA");
    assert_eq!(result["commodity"], json!("¥"), "{result}");
    assert!(result.get("warning").is_none(), "{result}");
    assert!(
        tree.read("main.journal")
            .contains("P 2026-06-30 TOYOTA ¥2612\n"),
        "{}",
        tree.read("main.journal")
    );
}

/// Books in bare numbers get bare prices, as they always did, with a note
/// suggesting a `currency:` tag until one says what their bare numbers are.
#[tokio::test]
async fn a_bare_number_book_keeps_bare_prices() {
    const BOOK: &str = "\
commodity 1.0000 VTI

P 2026-01-05 VTI 250.00

2026-01-05 buy vti
    assets:broker    10 VTI @ 250.00
    assets:cash
";
    for (directive, warned) in [
        ("commodity 1,000.00\n", true),
        ("commodity 1,000.00  ; currency: USD\n", false),
    ] {
        let journal = format!("{directive}{BOOK}");
        let feed = FakeFeed::new([("VTI", FakeQuote::Price("2026-06-30", dec(30000, 2)))])
            .currency("VTI", "USD");
        let tree = Tree::with(&journal, feed);
        let (_, status) = get(&tree, "/api/prices/status").await;
        assert_eq!(status["quoteCommodity"], json!(""), "{status}");
        let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let main = tree.read("main.journal");
        assert!(main.contains("P 2026-06-30 VTI 300.00\n"), "{main}");
        assert!(!main.contains("300.00 USD"), "no USD commodity: {main}");
        let result = result_for(&body, "VTI");
        assert_eq!(result["commodity"], json!(""), "{result}");
        match result["warning"].as_str() {
            Some(warning) if warned => {
                assert!(
                    warning.contains("Say which currency your bare numbers are"),
                    "{warning}"
                );
                assert!(warning.contains("currency: USD"), "{warning}");
            }
            None if !warned => {}
            other => panic!("{directive:?}: {other:?}"),
        }
    }
}

/// Books whose `$` is tagged `currency: CAD`: a Canadian close is written in
/// `$`, and a coin is fetched as its Canadian-dollar pair.
#[tokio::test]
async fn a_dollar_tagged_cad_takes_canadian_closes_and_coin_pairs() {
    let fixture = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/conversions/dollar-is-cad.journal"),
    )
    .expect("the fixture reads");
    let journal = format!(
        "{fixture}\ncommodity 1.00000000 BTC  ; type: crypto\n\n2026-03-01 Buy bitcoin\n    \
         assets:brokerage    0.1 BTC @ $90000.00\n    assets:bank:td\n"
    );
    let feed = FakeFeed::new([("SHOP", FakeQuote::Price("2026-07-02", dec(15500, 2)))])
        .currency("SHOP", "CAD");
    let tree = Tree::with(&journal, feed);
    let (_, status) = get(&tree, "/api/prices/status").await;
    let btc = status["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .find(|symbol| symbol["symbol"] == json!("BTC"))
        .cloned()
        .expect("BTC is held");
    assert_eq!(btc["yahooTicker"], json!("BTC-CAD"));

    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(result_for(&body, "SHOP")["commodity"], json!("$"));
    assert!(
        tree.read("main.journal")
            .contains("P 2026-07-02 SHOP $155.00\n"),
        "{}",
        tree.read("main.journal")
    );
}

/// The automatic updater writes through the same rule: SAP's backfilled
/// euro closes go in `€`, one request for the symbol.
#[tokio::test]
async fn an_auto_run_writes_each_close_in_its_currency() {
    let main = "\
commodity €1,000.00
commodity 1.0000 SAP

include prices.journal

2026-09-01 buy sap
    assets:broker    10 SAP @ €170.00
    assets:cash
";
    let prices = "\
; Market prices.

P 2026-10-30 SAP €175.00
";
    let feed = FakeFeed::with_history([(
        "SAP",
        FakeHistory::Closes(vec![
            ("2026-10-30", dec(17500, 2)),
            ("2026-11-06", dec(17800, 2)),
            ("2026-11-13", dec(18100, 2)),
        ]),
    )])
    .currency("SAP", "EUR");
    let tree = Tree::with_files(
        main,
        &[("prices.journal", prices), ("ledgeline.toml", AUTO_ON)],
        feed,
    );
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 1, "one request per symbol");
    assert_eq!(
        tree.read("prices.journal"),
        format!("{prices}P 2026-11-06 SAP €178.00\nP 2026-11-13 SAP €181.00\n")
    );
}

// ---------------------------------------------------------------------------
// Exchange rates (`exchangeRates`)
// ---------------------------------------------------------------------------

/// The invented rupee books with dollars and euros
/// (`fixtures/conversions/multi-currency.journal`).
fn multi_currency() -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/conversions/multi-currency.journal"),
    )
    .expect("the fixture reads")
}

/// `ledgeline.toml` ticking `currencies`, with any other `[ui]` lines.
fn ticking(currencies: &str, more: &str) -> String {
    format!("[ui]\nexchangeRates = [{currencies}]\n{more}")
}

/// One rate's row out of the status, by commodity.
fn rate_row<'a>(status: &'a Value, commodity: &str) -> &'a Value {
    status["rates"]
        .as_array()
        .expect("rates is an array")
        .iter()
        .find(|rate| rate["commodity"] == json!(commodity))
        .unwrap_or_else(|| panic!("no {commodity} in {status}"))
}

/// The status lists the books' currencies other than the most used (₹),
/// each with the pair its rate is fetched as: `$` keeps its `P $ ₹` lines,
/// `€` its `P € $` ones. Points, tokens and stocks are not currencies.
#[tokio::test]
async fn status_lists_each_currency_with_the_pair_its_rate_is_fetched_as() {
    let tree = Tree::with_files(
        &multi_currency(),
        &[("ledgeline.toml", &ticking("\"€\"", ""))],
        FakeFeed::new([]),
    );
    let (status, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ratesIn"], json!("₹"));
    let listed: Vec<&Value> = body["rates"]
        .as_array()
        .expect("rates")
        .iter()
        .map(|rate| &rate["commodity"])
        .collect();
    assert_eq!(listed, [&json!("$"), &json!("€")]);
    let euro = rate_row(&body, "€");
    assert_eq!(euro["code"], json!("EUR"));
    assert_eq!(euro["ticked"], json!(true));
    assert_eq!(euro["from"], json!("€"));
    assert_eq!(euro["to"], json!("$"));
    assert_eq!(euro["yahooTicker"], json!("EURUSD=X"));
    assert_eq!(euro["due"], json!(true), "€660 still held: {euro}");
    assert_eq!(
        euro["journalId"],
        json!("main.journal"),
        "beside its own P lines"
    );
    assert_eq!(euro["note"], Value::Null);
    let dollar = rate_row(&body, "$");
    assert_eq!(dollar["yahooTicker"], json!("USDINR=X"));
    assert_eq!(dollar["ticked"], json!(false));

    // One currency: nothing to connect, nothing listed.
    let (_, body) = get(&Tree::held(), "/api/prices/status").await;
    assert_eq!(body["ratesIn"], Value::Null);
    assert_eq!(body["rates"], json!([]));
}

/// A press fetches each ticked currency held at the latest close, as its
/// pair's ticker, and writes it in the books' own symbols, in date order,
/// beside the pair's own lines. Unticked `$` is not fetched.
///
/// hledger reads the line: `hledger -f main.journal bal -X ₹` on a copy
/// values the euro cash with it (checked with hledger 2.0.99).
#[tokio::test]
async fn the_button_fetches_a_ticked_rate_in_the_books_own_symbols() {
    let feed = FakeFeed::new([
        ("EURUSD=X", FakeQuote::Price("2026-07-02", dec(11234, 4))),
        ("USDINR=X", FakeQuote::Price("2026-07-02", dec(8550, 2))),
    ])
    .currency("EURUSD=X", "USD")
    .currency("USDINR=X", "INR");
    let books = multi_currency();
    let tree = Tree::with_files(&books, &[("ledgeline.toml", &ticking("\"€\"", ""))], feed);
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("main.journal"),
        books.replace(
            "P 2026-06-30 SAP €180.00\n",
            "P 2026-06-30 SAP €180.00\nP 2026-07-02 € $1.1234\n"
        )
    );
    let euro = result_for(&body, "€");
    assert_eq!(euro["outcome"], json!("updated"), "{euro}");
    assert_eq!(euro["rate"], json!(true));
    assert_eq!(euro["yahooTicker"], json!("EURUSD=X"));
    assert_eq!(euro["commodity"], json!("$"));
    assert_eq!(euro["journalId"], json!("main.journal"));
    assert!(
        body["results"]
            .as_array()
            .expect("results")
            .iter()
            .all(|r| r["yahooTicker"] != json!("USDINR=X")),
        "$ is not ticked: {body}"
    );
    assert!(
        result_for(&body, "AAPL").get("rate").is_none(),
        "a stock is no rate"
    );

    // Again: already current, nothing added.
    let (_, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(result_for(&body, "€")["outcome"], json!("duplicate"));
}

/// Dollar books holding euro cash, with a stock so the button shows.
const EURO_CASH: &str = "\
commodity $1,000.00
commodity €1,000.00
commodity 1.0000 AAPL

account assets:bank      ; type: C
account assets:cash:eur  ; type: C
account assets:broker    ; type: A
account equity:opening   ; type: E

2026-01-02 opening
    assets:bank        $9,000.00
    equity:opening

2026-01-05 buy apple
    assets:broker    10 AAPL @ $200.00
    assets:bank

2026-02-01 euros
    assets:cash:eur      €500.00 @@ $540.00
    assets:bank
";

/// Books that write the pair the other way round (`P $ €0.92`) get it the
/// same way: `USDEUR=X`, written `P DATE $ €…`. A same-day `P $ ₹` line is
/// a different rate, not a duplicate.
#[tokio::test]
async fn a_reversed_pair_keeps_its_direction_and_a_rate_in_another_currency_is_no_duplicate() {
    let prices = "; Market prices.\n\nP 2026-02-01 $ €0.92\nP 2026-07-02 $ ₹85.00\n";
    let feed = FakeFeed::new([("USDEUR=X", FakeQuote::Price("2026-07-02", dec(9123, 4)))])
        .currency("USDEUR=X", "EUR");
    let tree = Tree::with_files(
        &format!("{EURO_CASH}\ninclude prices.journal\n"),
        &[
            ("prices.journal", prices),
            ("ledgeline.toml", &ticking("\"€\"", "")),
        ],
        feed,
    );
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rate = result_for(&body, "$");
    assert_eq!(rate["outcome"], json!("updated"), "{rate}");
    assert_eq!(rate["commodity"], json!("€"));
    assert_eq!(rate["yahooTicker"], json!("USDEUR=X"));
    assert_eq!(
        tree.read("prices.journal"),
        format!("{prices}P 2026-07-02 $ €0.9123\n")
    );
}

/// [`EURO_CASH`] with pound cash as well, its prices in `prices.journal`.
fn euro_and_pound_cash() -> String {
    format!(
        "commodity £1,000.00\naccount assets:cash:gbp  ; type: C\n\n{EURO_CASH}\n\
         2026-02-03 pounds\n    assets:cash:gbp      £300.00 @@ $380.00\n    assets:bank\n\n\
         include prices.journal\n"
    )
}

/// Books that price the dollar in both euros and pounds (`P $ €…` and
/// `P $ £…`) have two rates for one commodity, `$`: `USDEUR=X` and
/// `USDGBP=X`. A press with both ticked fetches and writes both, as the
/// automatic run does, each beside the other in date-then-text order.
#[tokio::test]
async fn two_ticked_rates_that_price_one_commodity_are_both_fetched() {
    let prices = "; Market prices.\n\nP 2026-02-01 $ €0.92\nP 2026-02-01 $ £0.79\n";
    let feed = FakeFeed::new([
        ("USDEUR=X", FakeQuote::Price("2026-07-02", dec(9123, 4))),
        ("USDGBP=X", FakeQuote::Price("2026-07-02", dec(7812, 4))),
    ])
    .currency("USDEUR=X", "EUR")
    .currency("USDGBP=X", "GBP");
    let tree = Tree::with_files(
        &euro_and_pound_cash(),
        &[
            ("prices.journal", prices),
            ("ledgeline.toml", &ticking("\"€\", \"£\"", "")),
        ],
        feed,
    );
    let (_, status) = get(&tree, "/api/prices/status").await;
    for (commodity, ticker) in [("€", "USDEUR=X"), ("£", "USDGBP=X")] {
        let row = rate_row(&status, commodity);
        assert_eq!(row["yahooTicker"], json!(ticker), "{row}");
        assert_eq!(row["due"], json!(true), "{row}");
        assert_eq!(row["journalId"], json!("prices.journal"), "{row}");
    }

    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let rates: Vec<(&Value, &Value, &Value)> = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter(|result| result["rate"] == json!(true))
        .map(|result| {
            (
                &result["yahooTicker"],
                &result["outcome"],
                &result["commodity"],
            )
        })
        .collect();
    assert_eq!(
        rates.len(),
        2,
        "one result per ticked rate, both pricing $: {body}"
    );
    for (ticker, commodity) in [("USDEUR=X", "€"), ("USDGBP=X", "£")] {
        assert!(
            rates.contains(&(&json!(ticker), &json!("updated"), &json!(commodity))),
            "{ticker} written in {commodity}: {body}"
        );
    }
    assert_eq!(
        tree.read("prices.journal"),
        format!("{prices}P 2026-07-02 $ £0.7812\nP 2026-07-02 $ €0.9123\n")
    );

    // Again: both already current.
    let (_, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    let outcomes: Vec<&Value> = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter(|result| result["rate"] == json!(true))
        .map(|result| &result["outcome"])
        .collect();
    assert_eq!(
        outcomes,
        [&json!("duplicate"), &json!("duplicate")],
        "{body}"
    );
}

/// The same two rates, when the file holding their `P` lines can't be
/// written (a link out of the folder): both go to one new
/// `prices/USD.prices`, whose header names both currencies.
#[cfg(unix)]
#[tokio::test]
async fn two_rates_that_price_one_commodity_share_a_new_file_named_for_both() {
    // Visible: an include never reads a hidden location, as `.tmpXXXX` is.
    let outside = tempfile::Builder::new()
        .prefix("shared-fx")
        .tempdir()
        .expect("temp dir");
    let shared = outside.path().join("fx.journal");
    std::fs::write(&shared, "P 2026-02-01 $ €0.92\nP 2026-02-01 $ £0.79\n").expect("write");
    let dir = TempDir::new().expect("temp dir");
    std::os::unix::fs::symlink(&shared, dir.path().join("fx.journal")).expect("link");
    let main = euro_and_pound_cash().replace(
        "include prices.journal\n",
        "include fx.journal\ninclude prices/*.prices\n",
    );
    std::fs::write(dir.path().join("main.journal"), &main).expect("write");
    // The glob must match something, as in hledger.
    std::fs::create_dir(dir.path().join("prices")).expect("mkdir");
    std::fs::write(
        dir.path().join("prices/AAPL.prices"),
        "P 2026-01-02 AAPL $190.00\n",
    )
    .expect("write");
    std::fs::write(
        dir.path().join("ledgeline.toml"),
        ticking("\"€\", \"£\"", ""),
    )
    .expect("write");
    let feed = FakeFeed::new([
        ("USDEUR=X", FakeQuote::Price("2026-07-02", dec(9123, 4))),
        ("USDGBP=X", FakeQuote::Price("2026-07-02", dec(7812, 4))),
    ])
    .currency("USDEUR=X", "EUR")
    .currency("USDGBP=X", "GBP");
    let requests = Arc::clone(&feed.requests);
    let state = AppState::from_journal_path(dir.path().join("main.journal"))
        .expect("the scratch journal opens")
        .with_app_dirs(AppDirs::under(dir.path().join("app")))
        .with_price_source(Arc::new(feed));
    let tree = Tree {
        dir,
        state,
        requests,
    };

    let (_, status) = get(&tree, "/api/prices/status").await;
    for commodity in ["€", "£"] {
        let row = rate_row(&status, commodity);
        assert_eq!(row["journalId"], json!("prices/USD.prices"), "{row}");
        assert_eq!(row["create"], json!(true), "{row}");
    }
    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        tree.read("prices/USD.prices"),
        "; Exchange rates for $ in € and £, one `P` line per date.\n\
         ; Ledgeline adds to this file from Holdings → Update prices; hledger reads it\n\
         ; for valuation.\nP 2026-07-02 $ £0.7812\nP 2026-07-02 $ €0.9123\n"
    );
    assert_eq!(tree.read("main.journal"), main, "already included");
    assert_eq!(
        std::fs::read_to_string(&shared).expect("read"),
        "P 2026-02-01 $ €0.92\nP 2026-02-01 $ £0.79\n",
        "never written through the link"
    );
}

/// Books that name the dollar `USD` and alias it `$` read `P … € $1.12` as
/// `P … € USD 1.12`, as hledger does: a rate on record in the alias, on
/// either side of the pair, is already current, never written again in
/// the canonical spelling.
#[tokio::test]
async fn a_rate_written_with_a_commodity_alias_is_no_new_rate() {
    let books = euro_and_pound_cash().replace(
        "commodity $1,000.00\n",
        "commodity USD 1,000.00  ; alias: $\n",
    );
    let prices = "P 2026-07-02 € $1.1234\nP 2026-07-02 $ £0.7812\n";
    let feed = FakeFeed::new([
        ("EURUSD=X", FakeQuote::Price("2026-07-02", dec(11234, 4))),
        ("USDGBP=X", FakeQuote::Price("2026-07-02", dec(7812, 4))),
    ])
    .currency("EURUSD=X", "USD")
    .currency("USDGBP=X", "GBP");
    let tree = Tree::with_files(
        &books,
        &[
            ("prices.journal", prices),
            ("ledgeline.toml", &ticking("\"€\", \"£\"", "")),
        ],
        feed,
    );
    let (code, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    for (symbol, ticker) in [("€", "EURUSD=X"), ("USD", "USDGBP=X")] {
        let result = body["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|result| result["yahooTicker"] == json!(ticker))
            .unwrap_or_else(|| panic!("no {ticker} in {body}"));
        assert_eq!(result["symbol"], json!(symbol), "{result}");
        assert_eq!(result["outcome"], json!("duplicate"), "{result}");
    }
    assert_eq!(tree.read("prices.journal"), prices);
}

/// A reply in another currency than the pair's is never recorded.
#[tokio::test]
async fn a_rate_answered_in_the_wrong_currency_is_refused() {
    let feed = FakeFeed::new([("EURUSD=X", FakeQuote::Price("2026-07-02", dec(11, 1)))])
        .currency("EURUSD=X", "EUR");
    let tree = Tree::with_files(
        &format!("{EURO_CASH}\ninclude prices.journal\n"),
        &[
            ("prices.journal", PRICES_HEADER),
            ("ledgeline.toml", &ticking("\"€\"", "")),
        ],
        feed,
    );
    let (status, body) = post_json(
        &tree,
        "/api/prices/update",
        json!({"journalId": "prices.journal"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rate = result_for(&body, "€");
    assert_eq!(rate["outcome"], json!("refused"), "{rate}");
    assert!(
        rate["warning"]
            .as_str()
            .expect("why")
            .contains("in EUR, not USD"),
        "{rate}"
    );
    assert_eq!(tree.read("prices.journal"), PRICES_HEADER);
}

/// A journal with no prices at all: the press creates the `prices/` layout,
/// and the rate's file is named by its currency's code.
#[tokio::test]
async fn a_first_rate_gets_a_prices_file_named_by_its_code() {
    let feed = FakeFeed::new([
        ("AAPL", FakeQuote::Price("2026-07-02", dec(21000, 2))),
        ("EURUSD=X", FakeQuote::Price("2026-07-02", dec(11234, 4))),
    ])
    .currency("EURUSD=X", "USD");
    let tree = Tree::with_files(
        EURO_CASH,
        &[("ledgeline.toml", &ticking("\"€\"", ""))],
        feed,
    );
    let (status, body) = post_json(&tree, "/api/prices/update", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        result_for(&body, "€")["journalId"],
        json!("prices/EUR.prices")
    );
    assert_eq!(
        tree.read("prices/EUR.prices"),
        "; Exchange rates for € in $, one `P` line per date.\n\
         ; Ledgeline adds to this file from Holdings → Update prices; hledger reads it\n\
         ; for valuation.\nP 2026-07-02 € $1.1234\n"
    );
    assert!(
        tree.read("prices/AAPL.prices")
            .contains("P 2026-07-02 AAPL $210.00")
    );
    assert!(
        tree.read("main.journal")
            .ends_with("include prices/*.prices\n")
    );
}

/// Dollar books where euros are only used for a trip: drawn on 11-03, spent
/// to zero on 11-05, with a prices folder the journal already reads.
const TRIP_MAIN: &str = "\
commodity $1,000.00
commodity €1,000.00

account assets:bank      ; type: C
account assets:cash:eur  ; type: C
account expenses:travel  ; type: X
account equity:opening   ; type: E

include prices/*.prices

2026-01-02 opening
    assets:bank        $9,000.00
    equity:opening

2026-11-03 euros for the trip
    assets:cash:eur      €200.00 @@ $232.00
    assets:bank

2026-11-05 spent in Lisbon
    expenses:travel      €200.00
    assets:cash:eur
";

fn trip_tree(settings: &str) -> Tree {
    let feed = FakeFeed::with_history([(
        "EURUSD=X",
        FakeHistory::Closes(vec![
            ("2026-10-30", dec(115, 2)),
            ("2026-11-06", dec(116, 2)),
            ("2026-11-12", dec(117, 2)),
        ]),
    )])
    .currency("EURUSD=X", "USD");
    Tree::with_files(
        TRIP_MAIN,
        &[
            ("prices/GBP.prices", "P 2026-01-01 £ $1.30\n"),
            ("ledgeline.toml", settings),
        ],
        feed,
    )
}

/// The automatic run asks of a rate what it asks of a stock: on Friday
/// 11-13 the latest rate (Thursday's) is not wanted, since the euros were
/// spent on the 5th, but both backfill weeks are. A week later nothing is
/// wanted any more, and nothing is asked.
#[tokio::test]
async fn an_auto_run_fetches_a_ticked_rate_for_the_weeks_it_was_used_then_stops() {
    let tree = trip_tree(&ticking(
        "\"€\"",
        "autoPrices = true\nautoPricesWeeks = 2\n",
    ));
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 1, "one request for the pair");
    assert_eq!(
        tree.read("prices/EUR.prices"),
        "; Exchange rates for € in $, one `P` line per date.\n\
         ; Ledgeline adds to this file from Holdings → Update prices; hledger reads it\n\
         ; for valuation.\nP 2026-10-30 € $1.15\nP 2026-11-06 € $1.16\n"
    );
    assert_eq!(
        tree.read("main.journal"),
        TRIP_MAIN,
        "the include was already there"
    );

    tree.state
        .run_auto_prices_once(friday_evening() + 7 * 86_400)
        .await;
    assert_eq!(tree.requests(), 1, "the euros are long spent");
    let (_, body) = get(&tree, "/api/prices/status").await;
    assert_eq!(body["auto"]["lastOutcome"], json!("up-to-date"));
    assert_eq!(rate_row(&body, "€")["due"], json!(false));
}

/// Ticking a currency is no consent: with `autoPrices` off nothing is
/// asked, and with it on an unticked currency is never fetched.
#[tokio::test]
async fn a_rate_rides_on_the_prices_opt_in_only() {
    let tree = trip_tree(&ticking("\"€\"", ""));
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 0, "autoPrices is off");

    let tree = trip_tree("[ui]\nautoPrices = true\nautoPricesWeeks = 2\n");
    tree.state.run_auto_prices_once(friday_evening()).await;
    assert_eq!(tree.requests(), 0, "€ is not ticked");
    assert!(!tree.path("prices/EUR.prices").exists());
}
