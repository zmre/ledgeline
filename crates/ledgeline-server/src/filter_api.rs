//! The reports' filter: an hledger query (`q=`) that narrows what a report
//! counts, over [`ledgeline_core::scope`].
//!
//! Every report route takes `q=`. Without one, its answer is what it was before
//! there were filters, byte for byte. With one, the same report comes back over
//! the matching postings, plus a `filter` object ([`WireFilter`]) that says what
//! was picked and anything the page should tell the reader about it.
//!
//! Budget is made of whole accounts, so it follows only a filter that picks
//! accounts ([`Reading::whole_accounts`]), and Holdings only one that picks
//! holdings, each a commodity in an account ([`Reading::whole_holdings`]). For
//! any other they come back empty, with `applied: false` and the reason:
//! figures for the whole books would pass for filtered ones.
//!
//! A filter that can't be used is a `400` whose `x-ledgeline-error` is
//! `filter`: the client keeps the figures it has and shows the sentence beside
//! the field.
//!
//! `GET /api/filter/preview` answers what a filter picks without a report.
//! `suggest`, `instead`, `narrow` and `examples` beside it help with writing one
//! ([`ledgeline_core::suggest`]), here and in the journal's search.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use ledgeline_core::Journal;
use ledgeline_core::holdings::AccountCommodities;
use ledgeline_core::reports::{Conversion, ShowIn};
use ledgeline_core::scope::{Entries, Filter, Scope};
use ledgeline_core::suggest::{Bar, Found, Kind, Place, Suggestion};
use ledgeline_core::view::series::GroupBy;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::journal_api::{
    chart_category, conditional, conditional_tagged, dated_etag, group_by, to_bytes,
};
use crate::reports_api::{compute, parse_date, today_utc};
use crate::{AppState, Snapshot};

/// `?q=&today=` — the filter, and the client's local date (default: today,
/// UTC), which a `find:` naming a relative period is read against.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct FilterQuery {
    q: Option<String>,
    today: Option<String>,
}

impl FilterQuery {
    /// The filter asked for; `None` for the whole books.
    pub(crate) fn parse(&self) -> Result<Option<Filter>, AppError> {
        let Some(text) = &self.q else {
            return Ok(None);
        };
        let today = parse_date("today", self.today.clone(), today_utc)?;
        Filter::parse(text, &today).map_err(|error| AppError::Filter(error.to_string()))
    }

    /// The same as Holdings reads it, where a bare word also names stocks
    /// ([`Vocabulary::holdings_filter`](ledgeline_core::suggest::Vocabulary::holdings_filter)):
    /// those of `snapshot`, which the figures must be of too.
    pub(crate) async fn on_holdings(
        &self,
        snapshot: &Arc<Snapshot>,
    ) -> Result<Option<Filter>, AppError> {
        let Some(text) = self.q.clone() else {
            return Ok(None);
        };
        let today = parse_date("today", self.today.clone(), today_utc)?;
        let snapshot = Arc::clone(snapshot);
        // Reads every posting once, to know the stocks.
        let Json(filter) = compute(move || {
            snapshot
                .view
                .vocabulary(&snapshot.journal)
                .holdings_filter(&text, &today)
                .map_err(|error| AppError::Filter(error.to_string()))
        })
        .await?;
        Ok(filter)
    }
}

/// Something the page should say about a filtered report.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FilterNote {
    /// What it is about: `single-transactions`, `tagged-entries`,
    /// `as-recorded`, `no-goals` or `no-holdings`.
    kind: &'static str,
    /// The sentence to show.
    message: String,
}

impl FilterNote {
    /// The Budget column is left out: a goal has no payee to match.
    pub(crate) fn no_goals() -> Self {
        Self {
            kind: "no-goals",
            message: "Budget goals are for whole accounts, and this filter picks single \
                      transactions, so the Budget column is left out."
                .to_string(),
        }
    }

    /// The investment boxes are left out: a position isn't made of postings.
    pub(crate) fn no_holdings() -> Self {
        Self {
            kind: "no-holdings",
            message: "Investments are left out of this page while a filter is on. Holdings shows \
                      them by account."
                .to_string(),
        }
    }

    /// Nothing picked converts to `target`.
    fn as_recorded(target: &str, anything_shown: bool) -> Self {
        Self {
            kind: "as-recorded",
            message: if anything_shown {
                as_recorded(target)
            } else {
                format!("Nothing in this filter can be shown in {target}.")
            },
        }
    }
}

/// What to say when nothing a filter picks converts to `target`.
pub(crate) fn as_recorded(target: &str) -> String {
    format!(
        "Nothing in this filter can be shown in {target}, so amounts are shown in the money they \
         were recorded in."
    )
}

/// A report of things a single posting is no part of, which a filter narrows by
/// whole accounts ([`Filter::whole_accounts`]) or holdings
/// ([`Filter::whole_holdings`]), and what the page says of it.
pub(crate) struct WholeOnly {
    /// Why it shows nothing for a filter that picks single transactions.
    pub(crate) single_transactions: &'static str,
    /// What it counts where single entries carry the filter's tag too.
    pub(crate) tagged_entries: &'static str,
}

/// `{query, applied, transactions, postings, notes}`: what a filter did to a
/// report.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireFilter {
    /// The filter as typed.
    query: String,
    /// `false` when the report can't follow the filter, and so has no figures.
    applied: bool,
    /// How many transactions have a posting the filter picks.
    transactions: usize,
    /// How many postings the filter picks.
    postings: usize,
    /// The accounts whose budget goals are counted, on the budget only.
    #[serde(skip_serializing_if = "Option::is_none")]
    goals: Option<BTreeSet<String>>,
    notes: Vec<FilterNote>,
}

/// A report, with what the request's filter did to it, and the money it chose
/// to be shown in when the request left that to it.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum Answer<T> {
    /// No filter, and nothing left to the report: the report alone.
    Whole(T),
    /// Asked for in the books' main money ([`Asked::MainMoney`]): the report's
    /// own fields, `mainMoney`, and `filter` when there is one.
    #[serde(rename_all = "camelCase")]
    InMainMoney {
        #[serde(flatten)]
        report: T,
        /// What it is shown in; `null` when it is as recorded, because the
        /// books have no money or nothing here converts to it.
        main_money: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        filter: Option<WireFilter>,
    },
    /// The report's own fields, and `filter`.
    Filtered {
        #[serde(flatten)]
        report: T,
        filter: WireFilter,
    },
}

/// What a request asks a report to be shown in.
#[derive(Debug, Clone)]
pub(crate) enum Asked {
    /// Exactly this.
    Exactly(Conversion),
    /// `value=main`: the money the books mostly use
    /// ([`ledgeline_core::reports::main_money`]), whatever it is, with the rest
    /// of this conversion as it is.
    MainMoney(Conversion),
}

impl From<Conversion> for Asked {
    fn from(conversion: Conversion) -> Self {
        Self::Exactly(conversion)
    }
}

impl<T> Answer<T> {
    /// The report alone, for a route that answers with something made of it.
    pub(crate) fn into_report(self) -> T {
        match self {
            Self::Whole(report)
            | Self::InMainMoney { report, .. }
            | Self::Filtered { report, .. } => report,
        }
    }
}

/// The books as one request reads them: whole, or through its filter.
pub(crate) struct Reading {
    snapshot: Arc<Snapshot>,
    picked: Option<(Filter, Arc<Scope>)>,
    applied: Cell<bool>,
    goals: RefCell<Option<BTreeSet<String>>>,
    notes: RefCell<Vec<FilterNote>>,
    /// Whether the report has a figure at all, as far as it says.
    anything_shown: Cell<bool>,
}

impl Reading {
    /// Walks the journal the first time a snapshot meets `filter`, so call it
    /// on the blocking pool.
    pub(crate) fn new(snapshot: Arc<Snapshot>, filter: Option<Filter>) -> Self {
        let picked = filter.map(|filter| {
            let scope = snapshot.view.scope(&snapshot.journal, &filter);
            (filter, scope)
        });
        Self {
            snapshot,
            picked,
            applied: Cell::new(true),
            goals: RefCell::default(),
            notes: RefCell::default(),
            anything_shown: Cell::new(true),
        }
    }

    pub(crate) fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub(crate) fn journal(&self) -> &Journal {
        &self.snapshot.journal
    }

    /// What a report counts.
    pub(crate) fn entries(&self) -> Entries<'_> {
        match &self.picked {
            Some((_, scope)) => scope.entries(self.journal()),
            None => (&self.journal().transactions).into(),
        }
    }

    pub(crate) fn filter(&self) -> Option<&Filter> {
        self.picked.as_ref().map(|(filter, _)| filter)
    }

    /// The accounts a report of `kind` counts: `None` for all of them, and an
    /// empty set, with a note that says why, when the filter doesn't pick
    /// accounts.
    pub(crate) fn whole_accounts(&self, kind: &WholeOnly) -> Option<BTreeSet<String>> {
        let (filter, scope) = self.picked.as_ref()?;
        let whole = filter.whole_accounts(self.journal(), scope);
        let differs = whole.as_ref().map(|accounts| accounts.differs);
        self.note_whole(kind, differs);
        Some(whole.map(|accounts| accounts.names).unwrap_or_default())
    }

    /// The holdings a report of `kind` counts: `None` for all of them, and
    /// none, with a note that says why, when the filter doesn't pick holdings.
    pub(crate) fn whole_holdings(&self, kind: &WholeOnly) -> Option<AccountCommodities> {
        let (filter, scope) = self.picked.as_ref()?;
        let whole = filter.whole_holdings(self.journal(), scope);
        self.note_whole(kind, whole.as_ref().map(|picked| picked.differs));
        Some(whole.map(|picked| picked.holdings).unwrap_or_default())
    }

    /// Say what the page should of a filter that picks whole things, single
    /// entries too when it `differs`, or (`None`) doesn't.
    fn note_whole(&self, kind: &WholeOnly, differs: Option<bool>) {
        let (note, message) = match differs {
            Some(false) => return,
            Some(true) => ("tagged-entries", kind.tagged_entries),
            None => {
                self.applied.set(false);
                ("single-transactions", kind.single_transactions)
            }
        };
        self.note(FilterNote {
            kind: note,
            message: message.to_string(),
        });
    }

    /// Say whose budget goals the report counts.
    pub(crate) fn counts_goals_of(&self, accounts: BTreeSet<String>) {
        self.goals.replace(Some(accounts));
    }

    /// Whether the report asked for follows the filter, as
    /// [`Self::whole_accounts`] or [`Self::whole_holdings`] found.
    pub(crate) fn applies(&self) -> bool {
        self.applied.get()
    }

    /// Say that the report has no figure: it leaves out what has no price.
    pub(crate) fn shows_nothing(&self) {
        self.anything_shown.set(false);
    }

    /// Have the page say `note` of a filtered answer.
    pub(crate) fn note(&self, note: FilterNote) {
        self.notes.borrow_mut().push(note);
    }

    /// `report` as the request gets it. `main_money` is `Some` when it asked
    /// for the books' main money.
    fn answer<T>(self, report: T, main_money: Option<Option<String>>) -> Answer<T> {
        let filter = self.picked.map(|(filter, scope)| WireFilter {
            query: filter.text().to_string(),
            applied: self.applied.get(),
            transactions: scope.transactions(),
            postings: scope.postings(),
            goals: self.goals.into_inner(),
            notes: self.notes.into_inner(),
        });
        match (main_money, filter) {
            (Some(main_money), filter) => Answer::InMainMoney {
                report,
                main_money,
                filter,
            },
            (None, Some(filter)) => Answer::Filtered { report, filter },
            (None, None) => Answer::Whole(report),
        }
    }
}

/// Run `job` on the blocking pool over what `filter` picks, shown as `asked`.
///
/// A filter can leave only money that the conversion can't show in the
/// commodity it names, though the whole books can be: the report then comes
/// back as recorded, with a note, where without a filter it is refused. The
/// main money is nobody's choice, so it is never refused: the report comes
/// back as recorded, filtered or not.
pub(crate) async fn filtered<T, F>(
    snapshot: Arc<Snapshot>,
    filter: Option<Filter>,
    asked: impl Into<Asked>,
    job: F,
) -> Result<Json<Answer<T>>, AppError>
where
    F: Fn(&Reading, &Conversion) -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    let asked = asked.into();
    compute(move || {
        let reading = Reading::new(snapshot, filter);
        let (conversion, by_default) = match asked {
            Asked::Exactly(conversion) => (conversion, false),
            Asked::MainMoney(conversion) => {
                let main = reading.snapshot().view.main_money(reading.journal())?;
                let show_in = main.map_or(ShowIn::AsRecorded, ShowIn::In);
                (
                    Conversion {
                        show_in,
                        ..conversion
                    },
                    true,
                )
            }
        };
        let (report, shown_in) = match (job(&reading, &conversion), &conversion.show_in) {
            (Err(AppError::Unconvertible(_)), ShowIn::In(target))
                if by_default || reading.filter().is_some() =>
            {
                reading.notes.take();
                let recorded = Conversion {
                    show_in: ShowIn::AsRecorded,
                    ..conversion.clone()
                };
                let report = job(&reading, &recorded)?;
                let note = FilterNote::as_recorded(&target.0, reading.anything_shown.get());
                reading.notes.borrow_mut().insert(0, note);
                (report, None)
            }
            (report, _) => (report?, conversion.target().map(|target| target.0.clone())),
        };
        Ok(reading.answer(report, by_default.then_some(shown_in)))
    })
    .await
}

/// `GET /api/filter/preview`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FilterPreview {
    /// How many transactions have a matching posting; `null` with an `error`.
    transactions: Option<usize>,
    /// How many postings match; `null` with an `error`.
    postings: Option<usize>,
    /// How many transactions there are.
    total_transactions: usize,
    /// Whether the filter picks whole accounts: account, `type:` and `tag:`
    /// terms only. What a budget goal can be narrowed by.
    accounts_only: bool,
    /// Why the filter can't be used, in a sentence; `null` when it can.
    error: Option<String>,
    /// What its bare words found by stock, on Holdings only.
    #[serde(skip_serializing_if = "Option::is_none")]
    found: Option<WireFound>,
}

/// What bare words found on Holdings: `{stocks, accounts, spelledOut}`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFound {
    /// The stocks, each `Name · SYMBOL`.
    stocks: Vec<String>,
    /// Whether the same words are in an account's name too.
    accounts: bool,
    /// The same filter for a page where a bare word is only an account; `null`
    /// when it can't be written.
    spelled_out: Option<String>,
}

impl From<Found> for WireFound {
    fn from(found: Found) -> Self {
        Self {
            stocks: found.stocks,
            accounts: found.accounts,
            spelled_out: found.spelled_out,
        }
    }
}

/// `?in=reports|holdings`: the page the field is on.
#[derive(Debug, Deserialize)]
pub(crate) struct PreviewQuery {
    #[serde(rename = "in")]
    place: Option<String>,
}

/// `GET /api/filter/preview?q=&in=&today=` — what a filter picks, for the line
/// under the field. A filter that can't be used is an answer here, not a
/// failure: `error` holds the sentence to show, and the counts are `null`.
/// Without `q`, or with an empty one, it counts the whole books. `in=holdings`
/// reads it as Holdings does, and adds `found` where a bare word found a stock.
pub(crate) async fn preview(
    State(state): State<AppState>,
    Query(query): Query<FilterQuery>,
    Query(asked): Query<PreviewQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let place = place(asked.place.as_deref())?;
    let today = parse_date("today", query.today.clone(), today_utc)?;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    let text = query.q.unwrap_or_default();
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let vocabulary = (place == Place::Holdings).then(|| snapshot.view.vocabulary(journal));
        let parsed = match &vocabulary {
            Some(vocabulary) => vocabulary.holdings_filter(&text, &today),
            None => Filter::parse(&text, &today),
        };
        let total_transactions = journal.transactions.len();
        to_bytes(&match parsed {
            Err(error) => FilterPreview {
                transactions: None,
                postings: None,
                total_transactions,
                accounts_only: false,
                error: Some(error.to_string()),
                found: None,
            },
            Ok(None) => FilterPreview {
                transactions: Some(total_transactions),
                postings: Some(journal.transactions.iter().map(|t| t.postings.len()).sum()),
                total_transactions,
                accounts_only: true,
                error: None,
                found: None,
            },
            Ok(Some(filter)) => {
                let scope = snapshot.view.scope(journal, &filter);
                FilterPreview {
                    transactions: Some(scope.transactions()),
                    postings: Some(scope.postings()),
                    total_transactions,
                    accounts_only: filter.accounts_only(),
                    error: None,
                    found: vocabulary
                        .and_then(|vocabulary| vocabulary.found_on_holdings(&filter))
                        .map(WireFound::from),
                }
            }
        })
    })
    .await
}

/// `?before=&after=&text=&in=reports|holdings|journal&today=`: the field as it stands.
#[derive(Debug, Deserialize)]
pub(crate) struct WritingQuery {
    /// The text before the cursor (`/api/filter/suggest`).
    before: Option<String>,
    /// The text after it.
    after: Option<String>,
    /// The whole text (`/api/filter/instead`).
    text: Option<String>,
    /// The field: `reports` (the default), the same one on `holdings`, or
    /// `journal`.
    #[serde(rename = "in")]
    place: Option<String>,
    /// The client's local date, for a `find:` that names a period.
    today: Option<String>,
}

/// The field `in=` names.
fn place(named: Option<&str>) -> Result<Place, AppError> {
    match named {
        None | Some("reports") => Ok(Place::Reports),
        Some("holdings") => Ok(Place::Holdings),
        Some("journal") => Ok(Place::Journal),
        Some(other) => Err(AppError::BadRequest(format!(
            "in={other:?} is none of reports, holdings and journal"
        ))),
    }
}

/// One suggestion: what it is, how much it picks, and the field once chosen.
#[derive(Debug, Serialize)]
struct WireSuggestion {
    kind: &'static str,
    label: String,
    /// Transactions, or for `accounts` accounts; `null` when not counted.
    count: Option<usize>,
    /// The new text up to the cursor, and after it.
    before: String,
    after: String,
    /// A payee's spellings, each a suggestion of its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    spellings: Vec<WireSuggestion>,
}

impl From<Suggestion> for WireSuggestion {
    fn from(suggestion: Suggestion) -> Self {
        Self {
            kind: match suggestion.kind {
                Kind::Accounts => "accounts",
                Kind::Account => "account",
                Kind::Payee => "payee",
                Kind::Tag => "tag",
                Kind::Type => "type",
                Kind::Commodity => "commodity",
                Kind::Holding => "holding",
                Kind::Status => "status",
                Kind::Text => "text",
            },
            label: suggestion.label,
            count: suggestion.count,
            before: suggestion.text.before,
            after: suggestion.text.after,
            spellings: suggestion.spellings.into_iter().map(Self::from).collect(),
        }
    }
}

/// `GET /api/filter/suggest?before=&after=&in=` — what the word at the cursor
/// could be: `{suggestions}`.
pub(crate) async fn suggest(
    State(state): State<AppState>,
    Query(query): Query<WritingQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct Body {
        suggestions: Vec<WireSuggestion>,
    }
    let place = place(query.place.as_deref())?;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let suggestions = snapshot.view.vocabulary(&snapshot.journal).suggest(
            query.before.as_deref().unwrap_or_default(),
            query.after.as_deref().unwrap_or_default(),
            place,
        );
        to_bytes(&Body {
            suggestions: suggestions.into_iter().map(WireSuggestion::from).collect(),
        })
    })
    .await
}

/// `GET /api/filter/instead?text=&in=&today=` — filters to use where `text`
/// finds nothing or can't be read: `{offers: [{reason, label, text,
/// transactions}]}`, every one of which finds something.
pub(crate) async fn instead(
    State(state): State<AppState>,
    Query(query): Query<WritingQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct WireOffer {
        /// What is wrong with the other filter, where there is something to say.
        reason: Option<String>,
        /// What choosing it does.
        label: String,
        text: String,
        transactions: usize,
    }
    #[derive(Serialize)]
    struct Body {
        offers: Vec<WireOffer>,
    }
    let place = place(query.place.as_deref())?;
    let today = parse_date("today", query.today.clone(), today_utc)?;
    let snapshot = state.snapshot();
    let etag = dated_etag(&snapshot, &today);
    conditional_tagged(snapshot, etag, &headers, move |snapshot| {
        let journal = &snapshot.journal;
        let offers = snapshot.view.vocabulary(journal).instead(
            query.text.as_deref().unwrap_or_default(),
            place,
            journal,
            &today,
        );
        to_bytes(&Body {
            offers: offers
                .into_iter()
                .map(|offer| WireOffer {
                    reason: offer.reason,
                    label: offer.label,
                    text: offer.text,
                    transactions: offer.transactions,
                })
                .collect(),
        })
    })
    .await
}

/// `?text=&by=payee|tag:NAME&name=&similar=1&category=`: the journal's search,
/// and a bar of its chart of that kind of account. No `name` is the money with no payee, or without the tag.
#[derive(Debug, Deserialize)]
pub(crate) struct NarrowQuery {
    text: Option<String>,
    by: String,
    name: Option<String>,
    similar: Option<String>,
    category: Option<String>,
}

/// `GET /api/filter/narrow?text=&by=&name=&similar=&category=` — the journal's search
/// `text`, narrowed to one bar of its chart: `{text}`.
pub(crate) async fn narrow(
    State(state): State<AppState>,
    Query(query): Query<NarrowQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct Body {
        text: String,
    }
    let tag = match group_by(&query.by)? {
        GroupBy::Payee => None,
        GroupBy::Tag(name) => Some(name),
        GroupBy::Auto | GroupBy::Account => {
            return Err(AppError::BadRequest(
                "by is payee or tag:NAME: an account has a filter of its own".to_string(),
            ));
        }
    };
    let category = chart_category(query.category.as_deref())?;
    conditional(state.snapshot(), &headers, move |snapshot| {
        let bar = Bar {
            tag: tag.as_deref(),
            name: query.name.as_deref(),
            similar: query.similar.as_deref() == Some("1"),
            category,
        };
        to_bytes(&Body {
            text: snapshot
                .view
                .vocabulary(&snapshot.journal)
                .narrowed(query.text.as_deref().unwrap_or_default(), bar),
        })
    })
    .await
}

/// `GET /api/filter/examples` — filters over names these books have, for the
/// syntax help: `{examples: [{text, means}]}`.
pub(crate) async fn examples(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    #[derive(Serialize)]
    struct WireExample {
        text: String,
        means: String,
    }
    #[derive(Serialize)]
    struct Body {
        examples: Vec<WireExample>,
    }
    conditional(state.snapshot(), &headers, |snapshot| {
        to_bytes(&Body {
            examples: snapshot
                .view
                .vocabulary(&snapshot.journal)
                .examples()
                .into_iter()
                .map(|example| WireExample {
                    text: example.text,
                    means: example.means,
                })
                .collect(),
        })
    })
    .await
}
