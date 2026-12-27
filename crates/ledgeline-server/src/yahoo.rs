//! A minimal client for Yahoo Finance's public chart JSON endpoint — the same
//! data source `pricehist`'s `yahoo` backend reads from (what the user's own
//! `update-prices.sh`/`get-historical-prices.sh` scripts used before this was a
//! button).
//!
//! Split into a network call ([`YahooClient::latest_close`],
//! [`YahooClient::daily_closes`]) and a pure parser ([`parse_chart_closes`]) so
//! the part that decides what "the price" is — which candle wins, how a null
//! close, a timezone offset and a still-trading session are handled — is
//! unit-tested against canned JSON (and a saved real response) with no network
//! involved.
//!
//! [`PriceFeed`] is the seam `prices_api` fetches through: production wires up
//! [`YahooClient`], and the integration tests wire up a fake that never leaves
//! the process. (Named `PriceFeed`, not `PriceSource` — `ledgeline_core::holdings`
//! already exports a `PriceSource` for a holding's price provenance, and reusing
//! the name here would read as the same concept when it is not.)

use async_trait::async_trait;
use ledgeline_core::reports::periods::{days_from_iso, iso_from_days};
use ledgeline_core::{Dec, DecError};
use reqwest::Url;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::Duration;
use thiserror::Error;

use crate::reports_api::unix_now;

/// The User-Agent every Yahoo request identifies itself with, unless it needs
/// to look like a browser (`yahoo_profile`'s crumb handshake). Yahoo's chart
/// endpoint 999s a client with no User-Agent at all.
pub(crate) const USER_AGENT: &str = "ledgeline/0.1 (+https://github.com/zmre/ledgeline)";

/// Every Yahoo request's default ceiling. reqwest's own default never times
/// out, and a hung connection must cost a failed fetch, not a request held
/// open indefinitely. A request may set a tighter one (`yahoo_profile` does).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The one HTTP client every Yahoo feed shares, so they pool connections (a
/// fresh client per feed, or per request, re-negotiates TLS each time).
///
/// Trusts the OS certificate store, else the bundled roots
/// ([`crate::http_client::build`]).
pub(crate) fn http_client() -> reqwest::Client {
    crate::http_client::build(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
    })
    .unwrap_or_default()
}

/// One fetched close: a calendar date and a per-unit quantity, still unstyled —
/// the caller renders it in the journal's own `AmountStyle`
/// (`ledgeline_core::edit::render_amount`).
///
/// `pub` (not `pub(crate)`): a fake [`PriceFeed`] built by the integration
/// tests, an external crate, has to be able to construct one.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedPrice {
    pub date: String,
    pub quantity: Dec,
}

/// One delayed market quote: what the chart endpoint's `meta`
/// says the instrument last traded at — `regularMarketPrice` at
/// `regularMarketTime`. Held in memory only (`intraday::QuoteCache`), never
/// written to any journal. `pub` for the same reason as [`FetchedPrice`].
#[derive(Debug, Clone, PartialEq)]
pub struct MarketQuote {
    /// Per-unit price, in `currency`.
    pub price: Dec,
    /// When it traded, Unix seconds.
    pub time: i64,
    /// The EXCHANGE's calendar date for `time` (its `gmtoffset` applied), so a
    /// 3pm New York quote read in Tokyo is still that day's.
    pub date: String,
    /// The quote's ISO currency (`USD`), when Yahoo says.
    pub currency: Option<String>,
}

/// What Yahoo says an instrument IS: the chart reply's
/// `meta.instrumentType` (`EQUITY`, `ETF`, `CRYPTOCURRENCY`, …), its name and
/// its exchange. Every chart reply carries these, so knowing that `BTC` was
/// answered by an ETF costs no extra request. `pub` for the same reason as
/// [`FetchedPrice`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Instrument {
    /// `meta.instrumentType`, upper-case as Yahoo sends it.
    pub instrument_type: Option<String>,
    /// `meta.longName`, else `meta.shortName`.
    pub name: Option<String>,
    /// `meta.fullExchangeName`, else `meta.exchangeName`.
    pub exchange: Option<String>,
}

impl Instrument {
    /// Yahoo's crypto feed: `instrumentType: "CRYPTOCURRENCY"`.
    #[must_use]
    pub fn is_crypto(&self) -> bool {
        self.instrument_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("CRYPTOCURRENCY"))
    }

    /// "Grayscale Bitcoin Mini Trust ETF (NYSEArca)", or the instrument type
    /// when Yahoo gave no name.
    #[must_use]
    pub fn describe(&self) -> String {
        let name = self
            .name
            .clone()
            .or_else(|| self.instrument_type.clone())
            .unwrap_or_else(|| "an unknown instrument".to_string());
        match &self.exchange {
            Some(exchange) => format!("{name} ({exchange})"),
            None => name,
        }
    }
}

/// One chart reply, as a [`PriceFeed`] hands it back: what was asked for
/// (`data`), plus the facts every reply's `meta` carries for free — the
/// delayed market quote, what the instrument is, and the currency its prices
/// are in. `pub` for the same reason as [`FetchedPrice`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChartReply<T> {
    pub data: T,
    pub quote: Option<MarketQuote>,
    pub instrument: Option<Instrument>,
    /// The currency every price in the reply is quoted in, as Yahoo spells it
    /// (`USD`, `EUR`, `GBp` for pence): `meta.currency`. `None` when the reply
    /// doesn't say.
    pub currency: Option<String>,
}

impl<T> ChartReply<T> {
    /// A reply that carried nothing beyond `data` — all a source without a
    /// `meta` (every test fake that predates it) can say.
    pub fn bare(data: T) -> Self {
        Self {
            data,
            quote: None,
            instrument: None,
            currency: None,
        }
    }
}

/// A failure fetching or decoding a quote. Distinct from "fetched fine but no
/// usable candle" (that is `Ok(None)`) — this is a transport/shape failure, and
/// the caller reports it as `fetch-error` rather than `not-found`. `pub` for
/// the same reason as [`FetchedPrice`].
#[derive(Debug, Error)]
pub enum YahooError {
    #[error("request to Yahoo Finance failed: {0}")]
    Http(String),
    /// Yahoo said "slow down": a `429`, or the `999` it answers a client it has
    /// decided is a bot. Its own variant, not folded into [`Self::Http`],
    /// because it means something different to a caller that runs unattended
    /// (`auto_prices`): any other failure is about ONE ticker, while this one
    /// is about US, and the right response is to stop asking for anything at
    /// all for a while rather than to carry on down the list.
    #[error("Yahoo Finance is limiting requests: {0}")]
    RateLimited(String),
    #[error("Yahoo Finance response could not be parsed: {0}")]
    Shape(String),
    #[error("price out of range: {0}")]
    Decimal(#[from] DecError),
}

/// Where `prices_api` fetches a quote from — the seam that lets the
/// integration tests substitute a fake for the real Yahoo client. `ticker` is
/// the SOURCE's own symbol (already resolved from the journal's `yahoo:` tag,
/// or the hledger symbol itself); `as_of` is `YYYY-MM-DD`, inclusive.
///
/// `pub` and re-exported from the crate root (see `lib.rs`) so
/// `AppState::with_price_source` — used only by the integration tests — can
/// take one from outside this crate.
#[async_trait]
pub trait PriceFeed: Send + Sync {
    async fn latest_close(
        &self,
        ticker: &str,
        as_of: &str,
    ) -> Result<Option<FetchedPrice>, YahooError>;

    /// Every COMPLETED daily close for `ticker` from `from` (`YYYY-MM-DD`,
    /// inclusive) up to now, ascending, one per date. Empty when the request
    /// succeeded but had nothing usable (an unknown or delisted ticker).
    ///
    /// The automatic updater's one request per symbol (`auto_prices`): the
    /// latest close and every backfilled week's close come out of the same
    /// answer, so how many weeks are wanted changes the size of the response,
    /// never the number of requests.
    async fn daily_closes(&self, ticker: &str, from: &str)
    -> Result<Vec<FetchedPrice>, YahooError>;

    /// [`Self::latest_close`], plus the market quote and instrument the same
    /// reply carried in its `meta` — so a close fetch refreshes the intraday
    /// cache for free and says what was priced. The
    /// default answers neither ([`ChartReply::bare`]).
    async fn latest_close_and_quote(
        &self,
        ticker: &str,
        as_of: &str,
    ) -> Result<ChartReply<Option<FetchedPrice>>, YahooError> {
        Ok(ChartReply::bare(self.latest_close(ticker, as_of).await?))
    }

    /// [`Self::daily_closes`], plus the reply's market quote and instrument;
    /// see [`Self::latest_close_and_quote`].
    async fn daily_closes_and_quote(
        &self,
        ticker: &str,
        from: &str,
    ) -> Result<ChartReply<Vec<FetchedPrice>>, YahooError> {
        Ok(ChartReply::bare(self.daily_closes(ticker, from).await?))
    }

    /// The latest delayed quote for `ticker` alone — `POST /api/prices/intraday`
    /// — in the reply's `quote`, with its instrument. No quote when the reply
    /// had none (an unknown ticker), and by default.
    async fn market_quote(&self, ticker: &str) -> Result<ChartReply<()>, YahooError> {
        let _ = ticker;
        Ok(ChartReply::bare(()))
    }
}

/// The real Yahoo Finance chart endpoint.
pub(crate) struct YahooClient {
    pub(crate) client: reqwest::Client,
}

impl YahooClient {
    pub(crate) fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl PriceFeed for YahooClient {
    async fn latest_close(
        &self,
        ticker: &str,
        as_of: &str,
    ) -> Result<Option<FetchedPrice>, YahooError> {
        Ok(fetch_latest_close(&self.client, ticker, as_of).await?.data)
    }

    async fn daily_closes(
        &self,
        ticker: &str,
        from: &str,
    ) -> Result<Vec<FetchedPrice>, YahooError> {
        Ok(fetch_daily_closes(&self.client, ticker, from).await?.data)
    }

    async fn latest_close_and_quote(
        &self,
        ticker: &str,
        as_of: &str,
    ) -> Result<ChartReply<Option<FetchedPrice>>, YahooError> {
        fetch_latest_close(&self.client, ticker, as_of).await
    }

    async fn daily_closes_and_quote(
        &self,
        ticker: &str,
        from: &str,
    ) -> Result<ChartReply<Vec<FetchedPrice>>, YahooError> {
        fetch_daily_closes(&self.client, ticker, from).await
    }

    async fn market_quote(&self, ticker: &str) -> Result<ChartReply<()>, YahooError> {
        // The smallest reply that carries `meta`: one day of daily candles.
        let bytes =
            send_chart(&self.client, ticker, &[("interval", "1d"), ("range", "1d")]).await?;
        parse_chart_reply(bytes.as_ref(), ())
    }
}

const CHART_BASE: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
/// A month of daily candles is far more than the 7-day lookback the bash
/// scripts used, and costs nothing extra: it is one request either way, and the
/// wider window is strictly more forgiving of a long weekend or a mutual fund
/// that only publishes its NAV a few times a month.
///
/// Relative to *Yahoo's* clock, not `as_of` — correct because every caller of
/// [`PriceFeed::latest_close`] passes today's date. The weekly backfill, which
/// does want a window of its own choosing, goes through
/// [`PriceFeed::daily_closes`] and explicit `period1`/`period2` instead.
const RANGE: &str = "1mo";

fn chart_url(ticker: &str) -> Result<Url, YahooError> {
    let mut url = Url::parse(CHART_BASE).map_err(|error| YahooError::Shape(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| YahooError::Shape("the chart endpoint URL cannot take a path".to_string()))?
        .push(ticker);
    Ok(url)
}

/// GET the chart endpoint for `ticker` and resolve the latest close dated
/// `<= as_of`. `Ok(None)` means the request succeeded but no usable candle was
/// found (an empty range, every close null, or every date after `as_of`); an
/// `Err` means the request itself, or the response's shape, could not be
/// trusted.
async fn fetch_latest_close(
    client: &reqwest::Client,
    ticker: &str,
    as_of: &str,
) -> Result<ChartReply<Option<FetchedPrice>>, YahooError> {
    let bytes = send_chart(client, ticker, &[("interval", "1d"), ("range", RANGE)]).await?;
    let latest = parse_chart_response(bytes.as_ref(), as_of, now_seconds())?;
    parse_chart_reply(bytes.as_ref(), latest)
}

/// GET the chart endpoint for `ticker`'s daily candles from `from` until now,
/// keeping the completed ones ([`parse_chart_closes`]).
///
/// `period2` is a day past now rather than now itself: it is exclusive, and
/// Yahoo snaps it to its own candle boundaries, so the slack costs nothing and
/// can never hide the session that just closed. The session that has NOT
/// closed is the parser's job to drop, not the URL's.
async fn fetch_daily_closes(
    client: &reqwest::Client,
    ticker: &str,
    from: &str,
) -> Result<ChartReply<Vec<FetchedPrice>>, YahooError> {
    let now = now_seconds();
    let period1 = (days_from_iso(from) * SECONDS_PER_DAY).to_string();
    let period2 = (now + SECONDS_PER_DAY).to_string();
    let bytes = send_chart(
        client,
        ticker,
        &[
            ("interval", "1d"),
            ("period1", period1.as_str()),
            ("period2", period2.as_str()),
        ],
    )
    .await?;
    let closes = parse_chart_closes(bytes.as_ref(), now)?;
    parse_chart_reply(bytes.as_ref(), closes)
}

const SECONDS_PER_DAY: i64 = 86_400;

/// The wall clock as Unix seconds, for the parser's "has this session closed
/// yet" question. Read once per request, here at the network edge, so the
/// parser itself stays a pure function of its inputs.
fn now_seconds() -> i64 {
    i64::try_from(unix_now()).unwrap_or(i64::MAX)
}

/// GET the chart endpoint for `ticker` with `query`, returning the body of a
/// SUCCESSFUL reply ([`check_chart_status`]).
pub(crate) async fn send_chart(
    client: &reqwest::Client,
    ticker: &str,
    query: &[(&str, &str)],
) -> Result<impl AsRef<[u8]> + use<>, YahooError> {
    let response = client
        .get(chart_url(ticker)?)
        .query(query)
        .send()
        .await
        .map_err(|error| YahooError::Http(error.to_string()))?;
    let status = response.status();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| YahooError::Http(error.to_string()))?;
    check_chart_status(status, &bytes)?;
    Ok(bytes)
}

/// A non-success status is an error whatever the body says. A `400` with a
/// well-formed `{"chart":{"result":null,"error":…}}` body is Yahoo REFUSING the
/// request, not answering "no data" — reading it as an empty success would let
/// a caller record coverage it never received. Yahoo's own description, when
/// the body carries one, is kept for the message.
pub(crate) fn check_chart_status(
    status: reqwest::StatusCode,
    bytes: &[u8],
) -> Result<(), YahooError> {
    if status.is_success() {
        return Ok(());
    }
    let detail = serde_json::from_slice::<ChartResponse>(bytes)
        .ok()
        .and_then(|parsed| parsed.chart.error)
        .and_then(ChartError::describe)
        .map(|description| format!(": {description}"))
        .unwrap_or_default();
    let message = format!("Yahoo Finance answered {status}{detail}");
    if is_rate_limit(status) {
        return Err(YahooError::RateLimited(message));
    }
    Err(YahooError::Http(message))
}

/// `429 Too Many Requests`, or Yahoo's own non-standard `999`, which it sends
/// a client it has decided is scraping too hard. Both mean "back off", not
/// "this ticker is bad".
fn is_rate_limit(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 999
}

/// The chart endpoint's reply — one shape for both the latest close (`quote`)
/// and the adjusted history (`adjclose`).
#[derive(Debug, Deserialize)]
pub(crate) struct ChartResponse {
    pub(crate) chart: Chart,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Chart {
    #[serde(default)]
    pub(crate) result: Option<Vec<ChartResult>>,
    #[serde(default)]
    pub(crate) error: Option<ChartError>,
}

/// Yahoo's `chart.error` object: `{"code":"Not Found","description":"…"}`.
#[derive(Debug, Deserialize)]
pub(crate) struct ChartError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

impl ChartError {
    /// The most specific text the error carries, if any.
    pub(crate) fn describe(self) -> Option<String> {
        self.description
            .or(self.code)
            .filter(|text| !text.trim().is_empty())
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChartResult {
    #[serde(default)]
    pub(crate) meta: ChartMeta,
    #[serde(default)]
    pub(crate) timestamp: Vec<i64>,
    pub(crate) indicators: Indicators,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ChartMeta {
    /// Seconds east of UTC for the exchange this symbol trades on. Shifting a
    /// candle's timestamp by this before taking its calendar date is what keeps
    /// a 4pm-close US stock from landing on tomorrow's date for a journal
    /// that's read in a timezone west of Greenwich (or the reverse, east of it).
    #[serde(default)]
    pub(crate) gmtoffset: Option<i64>,
    /// The exchange's current (or, out of hours, most recent or next) trading
    /// day, as Unix-second bounds. What tells a FINISHED day's candle from the
    /// one still forming: during market hours Yahoo's daily series ends with a
    /// candle for today whose `close` is NOT null — it is the last trade so
    /// far — and without this the button would record an intraday price as
    /// the day's close. See [`parse_chart_closes`].
    #[serde(default, rename = "currentTradingPeriod")]
    pub(crate) current_trading_period: Option<TradingPeriods>,
    /// The last trade's price — during the session a delayed intraday quote,
    /// after it the close. The intraday valuation reads it
    /// ([`parse_chart_quote`]); nothing ever records it as a close.
    #[serde(default, rename = "regularMarketPrice")]
    pub(crate) regular_market_price: Option<f64>,
    /// When [`Self::regular_market_price`] traded, Unix seconds.
    #[serde(default, rename = "regularMarketTime")]
    pub(crate) regular_market_time: Option<i64>,
    /// The instrument's trading currency, e.g. `USD`.
    #[serde(default)]
    pub(crate) currency: Option<String>,
    /// What the instrument is: `EQUITY`, `ETF`, `MUTUALFUND`,
    /// `CRYPTOCURRENCY`, … (`BTC` is an ETF, `BTC-USD` the coin).
    #[serde(default, rename = "instrumentType")]
    pub(crate) instrument_type: Option<String>,
    #[serde(default, rename = "longName")]
    pub(crate) long_name: Option<String>,
    #[serde(default, rename = "shortName")]
    pub(crate) short_name: Option<String>,
    #[serde(default, rename = "fullExchangeName")]
    pub(crate) full_exchange_name: Option<String>,
    #[serde(default, rename = "exchangeName")]
    pub(crate) exchange_name: Option<String>,
}

impl ChartMeta {
    /// What the reply says the instrument is, or `None` when it says nothing
    /// at all.
    fn instrument(&self) -> Option<Instrument> {
        let text = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let instrument = Instrument {
            instrument_type: text(&self.instrument_type),
            name: text(&self.long_name).or_else(|| text(&self.short_name)),
            exchange: text(&self.full_exchange_name).or_else(|| text(&self.exchange_name)),
        };
        (instrument != Instrument::default()).then_some(instrument)
    }
}

/// `meta.currentTradingPeriod`: `pre`, `regular` and `post` sessions. Only the
/// regular one decides anything — a close is the regular session's last trade.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct TradingPeriods {
    #[serde(default)]
    pub(crate) regular: Option<TradingPeriod>,
}

/// One session's bounds, in Unix seconds.
#[derive(Debug, Clone, Copy, Deserialize)]
pub(crate) struct TradingPeriod {
    pub(crate) start: i64,
    pub(crate) end: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Indicators {
    /// The raw closes (`fetch_latest_close`).
    #[serde(default)]
    pub(crate) quote: Vec<Quote>,
    /// The dividend-adjusted closes (`yahoo_history`), present only when asked
    /// for with `includeAdjustedClose`.
    #[serde(default)]
    pub(crate) adjclose: Vec<AdjClose>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Quote {
    #[serde(default)]
    close: Vec<Option<f64>>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AdjClose {
    #[serde(default)]
    pub(crate) adjclose: Vec<Option<f64>>,
}

/// The pure half of a fetch: given a chart response body, the latest
/// COMPLETED close dated `<= as_of`, or `None` when there is none.
///
/// A `null` close (Yahoo's marker for a holiday candle) is skipped, matching
/// the bash scripts' `awk '$1 == "P"' | tail -n1` — take the most recent
/// USABLE quote, not simply the most recent timestamp. So is the session still
/// trading at `now` ([`parse_chart_closes`]).
pub(crate) fn parse_chart_response(
    bytes: &[u8],
    as_of: &str,
    now: i64,
) -> Result<Option<FetchedPrice>, YahooError> {
    Ok(parse_chart_closes(bytes, now)?
        .into_iter()
        .rev()
        .find(|price| price.date.as_str() <= as_of))
}

/// Every completed daily close in a chart response, ascending, one per date
/// (`now` is Unix seconds).
///
/// "Completed" is decided by the EXCHANGE, through
/// `meta.currentTradingPeriod.regular`: a candle dated on that session's day
/// is dropped while `now` is before the session's end. Yahoo's daily series
/// carries today's candle all through the trading day with a live, non-null
/// close, and a price recorded from it is a mid-session last trade written
/// down as the day's close — wrong, and wrong silently, because the next
/// update dedupes on the date and never corrects it. The exchange's own
/// session bounds get this right for any market and any daylight-saving rule,
/// where a fixed "after 4pm New York" cut-off would not. A response with no
/// trading period at all (Yahoo omits it for some instruments) keeps every
/// candle: there is nothing to judge by, and that is how this read before.
///
/// A `null` close is skipped rather than read as zero, and so is a close of
/// zero or less (a delisted fund's), which is no price. Two candles on one date
/// (Yahoo can append a live candle sharing the last session's date) keep the
/// later one. An unknown ticker — `result: null` — is an empty answer, not an
/// error: there is genuinely nothing to price it at.
pub(crate) fn parse_chart_closes(bytes: &[u8], now: i64) -> Result<Vec<FetchedPrice>, YahooError> {
    let parsed: ChartResponse =
        serde_json::from_slice(bytes).map_err(|error| YahooError::Shape(error.to_string()))?;
    let Some(result) = parsed.chart.result.into_iter().flatten().next() else {
        return Ok(Vec::new());
    };
    let Some(quote) = result.indicators.quote.into_iter().next() else {
        return Ok(Vec::new());
    };
    let offset = result.meta.gmtoffset.unwrap_or(0);
    let live = result.meta.regular_market_time;
    // The day whose candle is still forming, if any: the regular session's
    // local date, while it has not yet ended.
    let open_session = result
        .meta
        .current_trading_period
        .and_then(|periods| periods.regular)
        .filter(|regular| now < regular.end)
        .map(|regular| candle_date(regular.start, offset));

    // A BTreeMap: ascending by date, and a later candle on the same date
    // overwrites the earlier one.
    let by_date: BTreeMap<String, f64> = result
        .timestamp
        .iter()
        .zip(quote.close.iter())
        .filter_map(|(&timestamp, close)| {
            let close = (*close).filter(|close| close.is_finite() && *close > 0.0)?;
            // The live candle is stamped with its last trade.
            let date = if live == Some(timestamp) {
                date_from_timestamp(timestamp, offset)
            } else {
                candle_date(timestamp, offset)
            };
            (open_session.as_deref() != Some(date.as_str())).then_some((date, close))
        })
        .collect();

    by_date
        .into_iter()
        .map(|(date, close)| {
            let quantity = Dec::parse(&close.to_string(), '.')?;
            Ok(FetchedPrice { date, quantity })
        })
        .collect()
}

/// The market quote in a chart response's `meta`, or `None` when it carries
/// no usable price and time (an unknown ticker's `result: null`, a
/// non-finite or non-positive price).
///
/// # Errors
/// [`YahooError::Shape`] for a body that is not the chart shape at all.
pub(crate) fn parse_chart_quote(bytes: &[u8]) -> Result<Option<MarketQuote>, YahooError> {
    let parsed: ChartResponse =
        serde_json::from_slice(bytes).map_err(|error| YahooError::Shape(error.to_string()))?;
    let Some(meta) = parsed
        .chart
        .result
        .into_iter()
        .flatten()
        .next()
        .map(|result| result.meta)
    else {
        return Ok(None);
    };
    let (Some(price), Some(time)) = (meta.regular_market_price, meta.regular_market_time) else {
        return Ok(None);
    };
    if !price.is_finite() || price <= 0.0 {
        return Ok(None);
    }
    // An unparseable float (an exponent form) is no quote, not a failed fetch:
    // the closes beside it may be perfectly good.
    let Ok(price) = Dec::parse(&price.to_string(), '.') else {
        return Ok(None);
    };
    Ok(Some(MarketQuote {
        price,
        time,
        date: date_from_timestamp(time, meta.gmtoffset.unwrap_or(0)),
        currency: meta.currency.filter(|currency| !currency.trim().is_empty()),
    }))
}

/// What a chart response's `meta` says the instrument is; `None` for an
/// unknown ticker's `result: null` or a `meta` that says nothing.
///
/// # Errors
/// [`YahooError::Shape`] for a body that is not the chart shape at all.
pub(crate) fn parse_chart_instrument(bytes: &[u8]) -> Result<Option<Instrument>, YahooError> {
    let parsed: ChartResponse =
        serde_json::from_slice(bytes).map_err(|error| YahooError::Shape(error.to_string()))?;
    Ok(parsed
        .chart
        .result
        .into_iter()
        .flatten()
        .next()
        .and_then(|result| result.meta.instrument()))
}

/// `data` with the quote, instrument and currency `bytes`' `meta` carries.
fn parse_chart_reply<T>(bytes: &[u8], data: T) -> Result<ChartReply<T>, YahooError> {
    Ok(ChartReply {
        data,
        quote: parse_chart_quote(bytes)?,
        instrument: parse_chart_instrument(bytes)?,
        currency: parse_chart_currency(bytes)?,
    })
}

/// The currency a chart response's prices are quoted in, `meta.currency`
/// trimmed; `None` for an unknown ticker's `result: null` or a blank one.
///
/// # Errors
/// [`YahooError::Shape`] for a body that is not the chart shape at all.
pub(crate) fn parse_chart_currency(bytes: &[u8]) -> Result<Option<String>, YahooError> {
    let parsed: ChartResponse =
        serde_json::from_slice(bytes).map_err(|error| YahooError::Shape(error.to_string()))?;
    Ok(parsed
        .chart
        .result
        .into_iter()
        .flatten()
        .next()
        .and_then(|result| result.meta.currency)
        .map(|currency| currency.trim().to_string())
        .filter(|currency| !currency.is_empty()))
}

/// The date of a daily candle that starts at `start`.
///
/// A reply gives one offset, today's, so a candle from summer time read in
/// winter comes out an hour early. That matters to an exchange rate, whose day
/// starts at midnight: 23:00 local time is really the next day's midnight. No
/// daily candle starts at 23:00 of its own day.
fn candle_date(start: i64, gmtoffset: i64) -> String {
    const HOUR: i64 = 3_600;
    let hour_early = (start + gmtoffset).rem_euclid(24 * HOUR) == 23 * HOUR;
    date_from_timestamp(start + if hour_early { HOUR } else { 0 }, gmtoffset)
}

/// A Unix timestamp, shifted by an exchange's UTC offset, as an ISO calendar
/// date — reusing the same civil-calendar math [`crate::reports_api::today_utc`]
/// is built on ([`iso_from_days`]), so a "today" computed there and a candle
/// date computed here can never disagree about what day it is.
pub(crate) fn date_from_timestamp(timestamp: i64, gmtoffset: i64) -> String {
    let days = (timestamp + gmtoffset).div_euclid(86_400);
    iso_from_days(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `now` long after every candle in these tests, so the completed-session
    /// filter never applies unless a test sets a trading period on purpose.
    const NOW: i64 = 4_000_000_000;

    fn body(timestamps: &str, closes: &str, gmtoffset: &str) -> String {
        format!(
            r#"{{"chart":{{"result":[{{"meta":{{"gmtoffset":{gmtoffset}}},
              "timestamp":[{timestamps}],
              "indicators":{{"quote":[{{"close":[{closes}]}}]}}}}],"error":null}}}}"#
        )
    }

    /// Days since the Unix epoch for a civil (y, m, d) — Howard Hinnant's
    /// `days_from_civil`, the standard algorithm and the forward direction of
    /// the one [`iso_from_days`] already implements. Kept as an INDEPENDENT
    /// implementation here (not calling into `iso_from_days`'s own crate) so
    /// these tests build genuinely-known timestamps rather than timestamps the
    /// function under test would agree with by construction.
    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    fn unix_seconds(y: i64, m: i64, d: i64, hour: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + hour * 3_600
    }

    /// Self-check: a well-known epoch constant, so a bug in [`days_from_civil`]
    /// itself fails loudly here rather than silently mis-dating every test below.
    #[test]
    fn days_from_civil_matches_a_known_epoch_constant() {
        assert_eq!(unix_seconds(2000, 1, 1, 0), 946_684_800);
        assert_eq!(unix_seconds(1970, 1, 1, 0), 0);
    }

    /// A run of daily candles ending after `as_of`: the latest one AT OR BEFORE
    /// `as_of` wins, not simply the last element.
    #[test]
    fn takes_the_latest_close_at_or_before_as_of() {
        let timestamps = format!(
            "{},{},{},{}",
            unix_seconds(2026, 6, 29, 12),
            unix_seconds(2026, 6, 30, 12),
            unix_seconds(2026, 7, 1, 12),
            unix_seconds(2026, 7, 2, 12),
        );
        let closes = "228.10,229.40,230.00,231.50";
        let parsed =
            parse_chart_response(body(&timestamps, closes, "0").as_bytes(), "2026-06-30", NOW)
                .unwrap();
        let price = parsed.expect("a price");
        assert_eq!(price.date, "2026-06-30");
        assert_eq!(price.quantity, Dec::parse("229.4", '.').unwrap());
    }

    /// Yahoo nulls out a still-forming (or holiday) candle; the parser must
    /// skip it and fall back to the last REAL close, not report a gap as a
    /// price of zero.
    #[test]
    fn skips_a_null_close_and_falls_back_to_the_prior_real_one() {
        let timestamps = format!(
            "{},{}",
            unix_seconds(2026, 6, 29, 12),
            unix_seconds(2026, 6, 30, 12),
        );
        let closes = "228.10,null";
        let parsed =
            parse_chart_response(body(&timestamps, closes, "0").as_bytes(), "2026-06-30", NOW)
                .unwrap();
        let price = parsed.expect("a price");
        assert_eq!(price.date, "2026-06-29");
        assert_eq!(price.quantity, Dec::parse("228.1", '.').unwrap());
    }

    /// A negative offset (west of Greenwich) can push a timestamp back a
    /// calendar day relative to raw UTC.
    #[test]
    fn applies_the_exchange_gmtoffset_before_taking_the_date() {
        // 2026-07-01T02:00:00Z, exchange at UTC-5 => local date is still 06-30.
        let timestamp = unix_seconds(2026, 7, 1, 2);
        let closes = "100.00";
        let parsed = parse_chart_response(
            body(&timestamp.to_string(), closes, "-18000").as_bytes(),
            "2026-07-01",
            NOW,
        )
        .unwrap();
        assert_eq!(parsed.unwrap().date, "2026-06-30");
    }

    /// Exchange rates' daily candles start at midnight in London, but the
    /// reply gives one offset, today's: read in winter, a summer day's candle
    /// is at 23:00 the day before.
    #[test]
    fn a_daily_candle_from_the_other_side_of_a_clock_change_keeps_its_date() {
        let dates = |timestamps: &[i64], offset: &str| {
            let closes = vec!["1.16"; timestamps.len()].join(",");
            let timestamps: Vec<String> = timestamps.iter().map(i64::to_string).collect();
            let body = body(&timestamps.join(","), &closes, offset);
            parse_chart_closes(body.as_bytes(), NOW)
                .unwrap()
                .into_iter()
                .map(|price| price.date)
                .collect::<Vec<_>>()
        };
        // Monday 2026-10-19 (summer time) and Monday 2026-10-26 (winter).
        let candles = [
            unix_seconds(2026, 10, 18, 23),
            unix_seconds(2026, 10, 26, 0),
        ];
        assert_eq!(dates(&candles, "0"), ["2026-10-19", "2026-10-26"]);
        // The other way round: read in summer, a winter candle is at 01:00.
        let candles = [unix_seconds(2026, 3, 27, 0), unix_seconds(2026, 3, 29, 23)];
        assert_eq!(dates(&candles, "3600"), ["2026-03-27", "2026-03-30"]);
    }

    /// The live candle is stamped with its last trade, not with midnight: one
    /// at 23:00 local time belongs to the day it says.
    #[test]
    fn a_last_trade_at_eleven_at_night_is_not_the_next_days() {
        let friday = unix_seconds(2026, 7, 3, 22);
        let body = format!(
            r#"{{"chart":{{"result":[{{"meta":{{"gmtoffset":3600,"regularMarketTime":{friday}}},
              "timestamp":[{},{friday}],
              "indicators":{{"quote":[{{"close":[1.16,1.17]}}]}}}}],"error":null}}}}"#,
            unix_seconds(2026, 7, 2, 23),
        );
        let closes = parse_chart_closes(body.as_bytes(), NOW).unwrap();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes[0].date, "2026-07-03");
        assert_eq!(closes[0].quantity, Dec::parse("1.17", '.').unwrap());
    }

    /// A delisted fund's candle can close at zero: that is no price.
    #[test]
    fn a_close_of_zero_or_less_is_no_close() {
        let timestamps = format!(
            "{},{},{}",
            unix_seconds(2026, 6, 29, 12),
            unix_seconds(2026, 6, 30, 12),
            unix_seconds(2026, 7, 1, 12),
        );
        let closes =
            parse_chart_closes(body(&timestamps, "228.10,0,-1", "0").as_bytes(), NOW).unwrap();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes[0].date, "2026-06-29");
    }

    /// Every candle postdates `as_of`: there is nothing usable yet.
    #[test]
    fn returns_none_when_every_candle_is_after_as_of() {
        let timestamp = unix_seconds(2026, 6, 30, 12);
        let closes = "229.40";
        let parsed = parse_chart_response(
            body(&timestamp.to_string(), closes, "0").as_bytes(),
            "2020-01-01",
            NOW,
        )
        .unwrap();
        assert!(parsed.is_none());
    }

    /// An unknown ticker: `result` is `null`, not an empty array.
    #[test]
    fn returns_none_for_a_null_result() {
        let parsed = parse_chart_response(
            br#"{"chart":{"result":null,"error":{"code":"Not Found","description":"No data found"}}}"#,
            "2026-06-30",
            NOW,
        )
        .unwrap();
        assert!(parsed.is_none());
    }

    /// A refused request is an error even when its body is a well-formed chart
    /// reply, and Yahoo's own description is kept for the message.
    #[test]
    fn a_non_success_status_is_an_error_whatever_the_body() {
        let refused = br#"{"chart":{"result":null,"error":{"code":"Not Found","description":"No data found"}}}"#;
        match check_chart_status(reqwest::StatusCode::NOT_FOUND, refused) {
            Err(YahooError::Http(message)) => {
                assert!(message.contains("404"), "{message}");
                assert!(message.contains("No data found"), "{message}");
            }
            other => panic!("expected an error, got {other:?}"),
        }
        assert!(check_chart_status(reqwest::StatusCode::BAD_GATEWAY, b"<html>").is_err());
        assert!(check_chart_status(reqwest::StatusCode::OK, b"{}").is_ok());
    }

    /// `429` and Yahoo's `999` are "slow down", a different thing from a bad
    /// ticker — the unattended updater stops on the first and carries on past
    /// the second.
    #[test]
    fn a_429_or_999_is_a_rate_limit_not_a_plain_failure() {
        for code in [429, 999] {
            let status = reqwest::StatusCode::from_u16(code).expect("a status");
            assert!(
                matches!(
                    check_chart_status(status, b""),
                    Err(YahooError::RateLimited(_))
                ),
                "{code}"
            );
        }
        assert!(matches!(
            check_chart_status(reqwest::StatusCode::NOT_FOUND, b""),
            Err(YahooError::Http(_))
        ));
    }

    /// A body with a regular session `start..end`, at UTC-4 (New York in
    /// summer), and one candle per `(timestamp, close)`.
    fn body_with_session(candles: &[(i64, &str)], start: i64, end: i64) -> String {
        let timestamps: Vec<String> = candles.iter().map(|(t, _)| t.to_string()).collect();
        let closes: Vec<&str> = candles.iter().map(|(_, c)| *c).collect();
        format!(
            r#"{{"chart":{{"result":[{{"meta":{{"gmtoffset":-14400,
              "currentTradingPeriod":{{"regular":{{"start":{start},"end":{end},"gmtoffset":-14400}}}}}},
              "timestamp":[{}],
              "indicators":{{"quote":[{{"close":[{}]}}]}}}}],"error":null}}}}"#,
            timestamps.join(","),
            closes.join(",")
        )
    }

    /// The bug the manual button had: mid-session, today's candle carries the
    /// last trade as a non-null close. Until the exchange's regular session
    /// ends it is not a close and must not be recorded as one; a second after
    /// the bell it is.
    #[test]
    fn todays_candle_counts_only_once_the_regular_session_has_ended() {
        // Thu 2026-07-02 and Fri 2026-07-03 sessions, 09:30-16:00 EDT.
        let thursday = unix_seconds(2026, 7, 2, 13) + 1_800;
        let friday_open = unix_seconds(2026, 7, 3, 13) + 1_800;
        let friday_close = unix_seconds(2026, 7, 3, 20);
        let body = body_with_session(
            &[(thursday, "100.5"), (friday_open, "101.25")],
            friday_open,
            friday_close,
        );

        let during = parse_chart_closes(body.as_bytes(), friday_close - 60).unwrap();
        assert_eq!(
            during.iter().map(|p| p.date.as_str()).collect::<Vec<_>>(),
            ["2026-07-02"],
            "the live candle is dropped"
        );
        let latest = parse_chart_response(body.as_bytes(), "2026-07-03", friday_close - 60)
            .unwrap()
            .expect("yesterday's close");
        assert_eq!(latest.date, "2026-07-02");

        let after = parse_chart_closes(body.as_bytes(), friday_close).unwrap();
        assert_eq!(
            after.iter().map(|p| p.date.as_str()).collect::<Vec<_>>(),
            ["2026-07-02", "2026-07-03"],
            "the session's end makes it a close"
        );
    }

    /// Over a weekend `currentTradingPeriod` names the last (ended) session, so
    /// nothing is dropped.
    #[test]
    fn an_ended_session_drops_nothing() {
        let friday_open = unix_seconds(2026, 7, 3, 13) + 1_800;
        let friday_close = unix_seconds(2026, 7, 3, 20);
        let body = body_with_session(&[(friday_open, "101.25")], friday_open, friday_close);
        let saturday = unix_seconds(2026, 7, 4, 12);
        assert_eq!(
            parse_chart_closes(body.as_bytes(), saturday).unwrap().len(),
            1
        );
    }

    /// Two candles sharing a date keep the later; a null is skipped; the
    /// result is ascending whatever order the candles came in.
    #[test]
    fn closes_are_one_per_date_ascending() {
        let a = unix_seconds(2026, 7, 1, 14);
        let b = unix_seconds(2026, 7, 1, 19);
        let c = unix_seconds(2026, 7, 2, 14);
        let body = body(&format!("{c},{a},{b}"), "null,1.5,2.5", "0");
        let closes = parse_chart_closes(body.as_bytes(), NOW).unwrap();
        assert_eq!(
            closes,
            vec![FetchedPrice {
                date: "2026-07-01".to_string(),
                quantity: Dec::parse("2.5", '.').unwrap(),
            }]
        );
    }

    /// A real saved response (`fixtures/yahoo/chart_SPY_1y_1d.json`, taken
    /// during the Monday 2026-09-28 session): its last candle is that live
    /// session, and only a `now` past `regular.end` lets it through.
    #[test]
    fn a_saved_mid_session_response_drops_its_live_candle() {
        const SPY_1Y: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/yahoo/chart_SPY_1y_1d.json"
        ));
        // `regularMarketTime` in that file: mid-session.
        let saved_at = 1_790_612_371;
        let closes = parse_chart_closes(SPY_1Y, saved_at).unwrap();
        assert_eq!(closes.last().map(|p| p.date.as_str()), Some("2026-09-25"));
        assert!(closes.len() > 200, "a year of closes");
        let closes = parse_chart_closes(SPY_1Y, 1_790_625_600).unwrap();
        assert_eq!(closes.last().map(|p| p.date.as_str()), Some("2026-09-28"));
    }

    /// The saved reply's `meta` is a mid-session quote, dated by the exchange.
    #[test]
    fn the_market_quote_comes_from_meta() {
        const SPY_1Y: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/yahoo/chart_SPY_1y_1d.json"
        ));
        let quote = parse_chart_quote(SPY_1Y)
            .unwrap()
            .expect("meta carries a quote");
        assert_eq!(quote.price, Dec::parse("766.29", '.').unwrap());
        assert_eq!(quote.time, 1_790_612_371);
        assert_eq!(quote.date, "2026-09-28");
        assert_eq!(quote.currency.as_deref(), Some("USD"));
    }

    #[test]
    fn no_price_or_an_unknown_ticker_is_no_quote() {
        let unknown = br#"{"chart":{"result":null,"error":null}}"#;
        assert_eq!(parse_chart_quote(unknown).unwrap(), None);
        let priceless = body("1", "1.0", "0");
        assert_eq!(parse_chart_quote(priceless.as_bytes()).unwrap(), None);
    }

    /// Recorded chart replies, fetched 2026-11-27 ~10:43 UTC.
    macro_rules! recorded {
        ($name:literal) => {
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/yahoo/chart_",
                $name,
                "_1mo_1d.json"
            ))
            .as_slice()
        };
    }

    /// `regularMarketTime` in the recorded BTC-USD reply: mid UTC day.
    const RECORDED_AT: i64 = 1_795_754_566;

    #[test]
    fn a_coins_reply_says_it_is_a_cryptocurrency() {
        let instrument = parse_chart_instrument(recorded!("BTC-USD"))
            .unwrap()
            .expect("meta names the instrument");
        assert!(instrument.is_crypto());
        assert_eq!(instrument.describe(), "Bitcoin USD (CCC)");
    }

    #[test]
    fn the_bare_btc_ticker_is_the_grayscale_etf() {
        let instrument = parse_chart_instrument(recorded!("BTC"))
            .unwrap()
            .expect("meta names the instrument");
        assert!(!instrument.is_crypto());
        assert_eq!(instrument.instrument_type.as_deref(), Some("ETF"));
        assert_eq!(
            instrument.describe(),
            "Grayscale Bitcoin Mini Trust ETF (NYSEArca)"
        );
    }

    #[test]
    fn an_unknown_coin_ticker_has_no_instrument_and_no_closes() {
        assert_eq!(parse_chart_instrument(recorded!("UNI-USD")).unwrap(), None);
        assert!(
            parse_chart_closes(recorded!("UNI-USD"), NOW)
                .unwrap()
                .is_empty()
        );
    }

    /// A coin trades every day: the UTC day still forming is dropped, the
    /// null-close day before it is skipped, and weekends are all there.
    #[test]
    fn a_coins_daily_closes_skip_the_forming_day_and_a_null_close() {
        let closes = parse_chart_closes(recorded!("BTC-USD"), RECORDED_AT).unwrap();
        let dates: Vec<&str> = closes.iter().map(|p| p.date.as_str()).collect();
        assert_eq!(
            dates.last(),
            Some(&"2026-11-25"),
            "11-27 forming, 11-26 null"
        );
        assert!(
            dates.contains(&"2026-11-21") && dates.contains(&"2026-11-22"),
            "a weekend"
        );
        let quote = parse_chart_quote(recorded!("BTC-EUR"))
            .unwrap()
            .expect("a quote");
        assert_eq!(quote.currency.as_deref(), Some("EUR"));
    }

    /// Every reply says what currency its prices are in, quote or no quote.
    #[test]
    fn a_reply_says_what_currency_its_prices_are_in() {
        assert_eq!(
            parse_chart_currency(recorded!("BTC-EUR"))
                .unwrap()
                .as_deref(),
            Some("EUR")
        );
        assert_eq!(
            parse_chart_currency(recorded!("BTC-USD"))
                .unwrap()
                .as_deref(),
            Some("USD")
        );
        // London quotes in pence, and a reply with no quote still says so.
        let pence = r#"{"chart":{"result":[{"meta":{"currency":"GBp"},"timestamp":[],
            "indicators":{"quote":[{"close":[]}]}}],"error":null}}"#;
        assert_eq!(
            parse_chart_currency(pence.as_bytes()).unwrap().as_deref(),
            Some("GBp")
        );
        assert_eq!(parse_chart_quote(pence.as_bytes()).unwrap(), None);
        let unknown = br#"{"chart":{"result":null,"error":null}}"#;
        assert_eq!(parse_chart_currency(unknown).unwrap(), None);
        let blank = body("1", "1.0", "0");
        assert_eq!(parse_chart_currency(blank.as_bytes()).unwrap(), None);
    }

    /// Sub-cent closes arrive as exponent-form floats; they still parse as
    /// exact decimals (Rust's `f64` `Display` never prints an exponent).
    #[test]
    fn a_micro_priced_tokens_closes_parse_as_plain_decimals() {
        let closes = parse_chart_closes(recorded!("PEPE24478-USD"), RECORDED_AT).unwrap();
        let last = closes.last().expect("closes");
        assert!(last.quantity.places >= 6, "{:?}", last.quantity);
        assert!(last.quantity.mantissa > 0);
    }

    /// Garbage in the body is a `Shape` error, not a panic or a silent `None`.
    #[test]
    fn malformed_json_is_a_shape_error() {
        let error = parse_chart_response(b"not json", "2026-06-30", NOW).unwrap_err();
        assert!(matches!(error, YahooError::Shape(_)));
    }
}
