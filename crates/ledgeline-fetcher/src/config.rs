//! The parsed recipe: every setting an args file can carry. These types are
//! shared by every module; `recipe` builds them from arguments and the rest
//! consume them.

use std::path::PathBuf;

use chrono::NaiveDate;

/// A complete recipe, after `@file` expansion and parsing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recipe {
    /// The summary (list) call.
    pub request: RequestSpec,
    /// Optional OpenAPI 3.x or Google Discovery document: a path (relative to
    /// the args file that named it) or an https URL.
    pub spec: Option<String>,
    /// Keychain profile name (`--auth=github`). Never a secret itself.
    pub auth: Option<ProfileName>,
    pub paging: Paging,
    /// `--rate=30/min`: at most this many requests per period.
    pub rate: Option<Rate>,
    /// `--detail-rate=80/min`: paces detail calls on their own, so `--rate`
    /// only paces the list call and its pages. `None`: detail calls share
    /// `--rate`. Kept outside [`DetailSpec`] so a shared args file can set
    /// it for recipes with and without a detail call.
    pub detail_rate: Option<Rate>,
    /// Where the records sit in the summary response (`--records=$.items`).
    /// `None` means the response body itself is the list.
    pub records: Option<JsonPath>,
    /// The record's date field (`--date=commit.committer.date`).
    pub date: Option<JsonPath>,
    /// Timezone for the CSV `date` column and the `since` filter (`--tz`);
    /// `None` is the local zone. Only `local`, `utc`, or a fixed offset
    /// like `-07:00` in this first version.
    pub tz: Option<String>,
    /// `--window=30d`: split the date range into windows of this many days.
    pub window_days: Option<u32>,
    /// `--cap=1000`: the most results the API returns for one query. A
    /// window whose reported total (`--total`) is over it is halved.
    pub cap: Option<u64>,
    /// `--total=total_count`: where the first page reports how many results
    /// matched.
    pub total: Option<JsonPath>,
    /// `--incomplete=incomplete_results`: a boolean the API sets when it
    /// returned a partial result set; the window is halved as for `--cap`.
    pub incomplete: Option<JsonPath>,
    /// `--epoch=2008-01-01`: where "fetch everything" starts. Default
    /// 1970-01-01.
    pub epoch: Option<NaiveDate>,
    /// `--server=URL`: replaces the spec's server for `--op` and
    /// `--detail-op` calls (GitHub Enterprise, a local fake).
    pub server: Option<String>,
    pub since: Since,
    /// `--until`; default today.
    pub until: Option<Until>,
    /// `--newest-first`: the list comes newest first by `--date`, so paging
    /// can stop at the first page that reaches back past the window.
    pub newest_first: bool,
    /// `--lookback=7d`: start the fetch this many days before `since`.
    pub lookback_days: u32,
    /// Optional per-record detail call.
    pub detail: Option<DetailSpec>,
    pub shape: Shape,
    /// `--id=${sha}`: the stable `id` column template.
    pub id: Option<Template>,
    pub cache: CacheSettings,
    /// `--var=NAME=VALUE`, usable as `${NAME}` in any template. A later
    /// `--var` with the same name replaces the earlier value in place.
    pub vars: Vec<(String, String)>,
    /// Directory relative paths in the recipe resolve against (the
    /// directory of the first args file, else the working directory).
    pub base_dir: PathBuf,
}

/// One HTTP call: either a raw URL or a spec operation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequestSpec {
    /// `--url=https://…` (may contain placeholders).
    pub url: Option<Template>,
    /// `--op=search/commits`: an operationId in `spec`.
    pub op: Option<String>,
    /// `--method=POST`; default GET (or the spec operation's method).
    pub method: Option<String>,
    /// `--param=name=value`, repeated. Path parameters of a spec operation
    /// are filled from these too.
    pub params: Vec<(String, Template)>,
    /// `--header=Name: value`, repeated.
    pub headers: Vec<(String, Template)>,
    /// `--body=@file.json` (read relative to `base_dir`) or an inline value.
    pub body: Option<Template>,
}

impl RequestSpec {
    /// Every template the request renders: URL, parameters, headers, body.
    pub fn templates(&self) -> Vec<&Template> {
        self.url
            .iter()
            .chain(self.params.iter().map(|(_, t)| t))
            .chain(self.headers.iter().map(|(_, t)| t))
            .chain(self.body.iter())
            .collect()
    }
}

/// A text with `${...}` placeholders, kept unrendered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Template(pub String);

/// A dotted path into JSON (`commit.committer.date`, `$.items`,
/// `files[0].filename`). A leading `$.` is optional.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JsonPath(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ProfileName(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Paging {
    #[default]
    None,
    /// RFC 8288 `Link: <…>; rel="next"` (GitHub).
    LinkHeader,
    /// The next page's full URL is at this path in the body (Ramp
    /// `page.next`).
    NextUrl(JsonPath),
    /// An opaque cursor at `path` in the body is sent back as query
    /// parameter `param` (or the body field of that name for POST). With
    /// `more`, paging goes on only while the boolean there is `true`
    /// (Stripe: `cursor:data[-1].id:starting_after:has_more`).
    Cursor {
        path: JsonPath,
        param: String,
        more: Option<JsonPath>,
    },
    /// Page numbers: `param` starting at `start`, stopping on an empty page.
    PageNumber { param: String, start: u64 },
    /// Offsets: `param` advanced by the number of records received.
    Offset { param: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub requests: u32,
    pub per_seconds: u32,
}

/// Where the fetch starts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Since {
    /// Read hledger's progress for a rules file: the newest date in
    /// `.seen.NAME`, else `.latest.NAME`, in the rules file's directory.
    /// The rules file is inferred from the args file's name (`x.largs` →
    /// `x.rules`); `--since=latest:FILE` names another. Nothing found means
    /// fetch everything.
    #[default]
    Latest,
    LatestOf(PathBuf),
    Date(NaiveDate),
    /// Everything (`--since=all`).
    All,
}

/// `--until`: a date, or a number of days before today (in `--tz`), for
/// APIs whose current day is still incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    Date(NaiveDate),
    DaysAgo(u32),
}

impl Until {
    /// The last day to fetch, given today.
    pub fn on(self, today: NaiveDate) -> NaiveDate {
        match self {
            Until::Date(d) => d,
            Until::DaysAgo(n) => today
                .checked_sub_days(chrono::Days::new(u64::from(n)))
                .unwrap_or(today),
        }
    }
}

/// `--detail-*`: one more call per record, cached.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailSpec {
    /// Placeholders here refer to the summary record's fields.
    pub request: RequestSpec,
    /// Where in the detail response the merged fields sit; `None` = root.
    /// Detail fields are reachable under the `detail.` prefix.
    pub records: Option<JsonPath>,
    pub ttl: Ttl,
    /// `--detail-paginate`: follow the detail response's own pages (GitHub
    /// lists a commit's files 300 to a page).
    pub paging: Paging,
    /// `--detail-concat=files`: the list each page holds. Later pages' items
    /// are appended to the first page's list, so the merged response looks
    /// like one long page. Without it each page must itself be a list.
    pub concat: Option<JsonPath>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ttl {
    /// Things that never change (commits).
    #[default]
    Forever,
    Seconds(u64),
}

/// How records become rows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shape {
    /// `--columns=date,sha,repo=repository.full_name`. Empty means every
    /// scalar field (`columns` command territory; the CSV header must then
    /// come from the spec).
    pub columns: Vec<Column>,
    /// `--explode=line_items`: one row per element.
    pub explode: Option<JsonPath>,
    /// `--group=sha`: `nrows` and `group` columns for hledger's `merge`.
    /// The list to expand is `explode` (or `slots`' list).
    pub group: Option<Template>,
    /// `--group-max=K`: fold the smallest rows of a group into `other`.
    pub group_max: Option<u32>,
    /// `--slots=files:ext:8`.
    pub slots: Option<Slots>,
    /// `--json=path`, repeated: the raw JSON of that path in one cell.
    pub json: Vec<JsonPath>,
    /// `--zip=names_path:values_path`: pair two parallel lists into named
    /// columns.
    pub zip: Option<(JsonPath, JsonPath)>,
    /// `--drop-empty`: drop list elements whose numeric element columns are
    /// all zero or missing (GitHub's binary files and pure renames), so they
    /// take no row or slot.
    pub drop_empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Header name.
    pub name: String,
    /// Path in the record; defaults to the name.
    pub path: JsonPath,
}

/// `--slots=LIST:KEY:N` with an optional per-slot column list
/// (`--slot-columns=ext,added,removed,net`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slots {
    pub list: JsonPath,
    pub key: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CacheSettings {
    /// `--cache-dir=PATH`; `None` = the OS cache dir.
    pub dir: Option<PathBuf>,
    /// `--no-cache`.
    pub disabled: bool,
}
