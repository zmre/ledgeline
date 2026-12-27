//! Reporter served in-process, for the iOS app (the `mobile` feature).
//!
//! [`Served`] is the desktop server's router and state with nothing that
//! listens, watches or starts a program: `/api` (bearer token required), the
//! SPA under `/app`, MBR's report pages at the root behind the same gate. The
//! app's scheme handler runs every request through [`Served::router`].
//!
//! **Access**: WebKit keeps no cookies a custom scheme sets, so the scheme
//! handler adds `Authorization: Bearer` to every request of this app's web
//! view; the pages' gate accepts it as it does on the desktop.
//!
//! **Freshness**: no watcher. [`Served::refresh`] finds what changed in the
//! folder and applies it as the desktop's watcher would.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{self, AccessToken, Security};

use crate::app::folder::{OpenFolder, Target};
use crate::app::mbr::MbrGate;
use crate::app::refresh::{self, RefreshState};
use crate::app::storage::Storage;
use crate::app::widget_files;
use crate::app::{APP, AppState, Follow, router_with_gate, track};

/// How MBR's own vault tells a file that isn't downloaded
/// ([`Served::open`]'s `mbr_probe`).
pub use mbr_core::vault::{Availability as MbrAvailability, AvailabilityProbe as MbrProbe};

pub use crate::app::native::{Capabilities, Native, NativeRequest, PrintJob, Printed, Reply};
pub use crate::app::refresh::{RefreshKind, Refreshed};
pub use crate::app::widget_files::WidgetFiles;
pub use mbr_core::pdf_config;
/// Apple Health data in the books: setup, and the CSVs the app keeps.
pub use reporter_core::health;

/// The origin the app loads the SPA and the report pages from.
pub const ORIGIN: &str = "ledgeline-reporter://localhost";

/// Why a folder didn't open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// In words.
    pub message: String,
    /// The files that have to be on the device first (MBR's settings and
    /// templates), relative to the folder. Their download was requested.
    pub not_downloaded: Vec<String>,
}

/// One open folder, served in-process. See the [module docs](self).
pub struct Served {
    state: AppState,
    folder: Arc<OpenFolder>,
    refresh: Arc<RefreshState>,
    router: Router,
    token: AccessToken,
    /// Widget files are written by one call at a time.
    widget_files: Mutex<()>,
}

impl Served {
    /// Open the folder `vault` is over, by the journal `main` when the user
    /// picked one. Reports whose journals can't be read yet don't keep it
    /// from opening: their own blocks say why.
    ///
    /// Must run inside a tokio runtime (MBR spawns its scan on it), on a
    /// thread that may block.
    ///
    /// # Errors
    /// Why the folder can't be opened.
    pub fn open(
        vault: Arc<dyn Vault>,
        main: Option<&VaultPath>,
        app_dirs: AppDirs,
        native: Option<Arc<dyn Native>>,
        mbr_probe: Option<MbrProbe>,
    ) -> Result<Self, Refused> {
        let refused = |message: String| Refused {
            message,
            not_downloaded: Vec::new(),
        };
        let token = AccessToken::generate().map_err(|e| refused(e.to_string()))?;
        let gate = MbrGate::new(token.clone(), 0, Vec::new())
            .map_err(|e| refused(e.to_string()))?
            .at_origin(ORIGIN);
        let target = Target {
            root: vault.root().to_path_buf(),
            journal: main.map(|main| vault.root().join(main.as_str())),
        };
        let state = AppState::new(app_dirs, native, false);
        let stamp = refresh::stamp(&*vault);
        let storage = Storage::Host {
            vault: Arc::clone(&vault),
            mbr_probe,
        };
        let folder = state
            .open_in(&target, storage, Follow::Nothing)
            .map_err(|message| {
                let blocking = refresh::blocking(&stamp);
                if !blocking.is_empty() {
                    vault.request_download(&blocking);
                }
                Refused {
                    message,
                    not_downloaded: blocking.iter().map(ToString::to_string).collect(),
                }
            })?;
        let refresh = Arc::new(RefreshState::new(&folder, stamp));
        let router = router_with_gate(
            state.clone(),
            Security::in_process(token.clone()),
            Arc::new(gate),
        );
        Ok(Self {
            state,
            folder,
            refresh,
            router,
            token,
            widget_files: Mutex::new(()),
        })
    }

    /// The whole router: hand it each request, in origin-form.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// The bearer token every `/api` request and report page needs. Per open
    /// folder, never persisted.
    #[must_use]
    pub fn token(&self) -> &str {
        self.token.as_str()
    }

    /// The document-start script that hands the token to the SPA on
    /// [`ORIGIN`], and to no report page.
    #[must_use]
    pub fn token_init_script(&self) -> String {
        security::token_init_script(&APP, ORIGIN, &self.token)
    }

    /// The folder's name, for the title.
    #[must_use]
    pub fn name(&self) -> String {
        self.folder.name()
    }

    /// The files the reports need that weren't on the device at the last
    /// look, relative to the folder. Their download was requested.
    #[must_use]
    pub fn downloading(&self) -> Vec<String> {
        self.refresh.pending()
    }

    /// Find what changed in the folder since the last look and apply it: on
    /// foreground, on pull-to-refresh, after a download and after the app's
    /// own writes. Must run inside a tokio runtime.
    pub async fn refresh(&self) -> Refreshed {
        refresh::refresh(&self.folder, &self.refresh).await
    }

    /// Write what the home-screen widgets draw into `out` (a folder of its
    /// own per set of books, made if missing): every report block and tracker
    /// as of today and as of tomorrow, so a widget is right after midnight
    /// without the app. Files whose contents haven't changed are left alone.
    ///
    /// Blocks: call it off the async workers. A report or journal that can't
    /// be read only affects its own blocks, which say why.
    ///
    /// # Errors
    /// Why the files couldn't be written.
    pub fn write_widget_files(&self, out: &Path) -> Result<WidgetFiles, String> {
        let now = chrono::Local::now();
        let today = now.date_naive();
        let days: Vec<String> = [Some(today), today.succ_opt()]
            .into_iter()
            .flatten()
            .map(|day| day.to_string())
            .collect();
        let written = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        self.write_widget_files_as_of(out, &days, &written)
    }

    /// [`Self::write_widget_files`] as of `days` (`YYYY-MM-DD`, today first),
    /// stamped `written`.
    ///
    /// # Errors
    /// As [`Self::write_widget_files`].
    pub fn write_widget_files_as_of(
        &self,
        out: &Path,
        days: &[String],
        written: &str,
    ) -> Result<WidgetFiles, String> {
        let _one = self
            .widget_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pinned = track::pinned(&self.state);
        widget_files::write(
            &self.folder,
            &widget_files::Request {
                pinned: &pinned,
                away: &self.downloading(),
                days,
                written,
            },
            out,
        )
    }
}

/// Write Reporter's sample `id` (`health`, …) into `folder` as of `today`
/// (`YYYY-MM-DD`): the report it opens on, relative to `folder`. An earlier
/// copy of the sample is overwritten; a folder with anything else is refused.
///
/// # Errors
/// Why it wasn't written, in words.
pub fn write_sample(folder: &Path, id: &str, today: &str) -> Result<&'static str, String> {
    let sample = reporter_core::samples::folder(id).ok_or_else(|| format!("no sample `{id}`"))?;
    crate::app::samples::write(folder, sample, today)?;
    Ok(sample.opens)
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use http_body_util::BodyExt as _;
    use ledgeline_core::vault::{Availability, LocalVault, MemVault};
    use tower::ServiceExt as _;

    use super::*;

    const REPORT: &str = "---\ntype: report\ntitle: Health\njournal: health.journal\n---\n\n\
        # Health\n\n```ledgeline-report\nbal fitness -W\n```\n";
    const JOURNAL: &str =
        "account fitness:run  ; track: sum, unit: mi\n\n2026-06-10 Run\n    (fitness:run)  3 mi\n";

    // `AppState::new` writes the page templates into `cache_dir`.
    static OPENING: Mutex<()> = Mutex::new(());

    fn dirs(dir: &Path) -> AppDirs {
        AppDirs {
            config_dir: Some(dir.join("config")),
            cache_dir: Some(dir.join("cache")),
            data_dir: Some(dir.join("data")),
            temp_dir: dir.to_path_buf(),
            hledger_bin: None,
            hledger_conf: Default::default(),
            portable: None,
        }
    }

    fn served(dir: &Path) -> Served {
        let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        let books = dir.join("books");
        std::fs::create_dir_all(&books).expect("books");
        std::fs::write(books.join("health.md"), REPORT).expect("report");
        std::fs::write(books.join("health.journal"), JOURNAL).expect("journal");
        let books = books.canonicalize().expect("canonical");
        Served::open(
            Arc::new(LocalVault::new(books)),
            None,
            dirs(dir),
            None,
            None,
        )
        .expect("opens")
    }

    async fn get(served: &Served, uri: &str, token: bool) -> (StatusCode, String, String) {
        let mut request = Request::builder()
            .uri(uri)
            .header(header::HOST, "localhost");
        if token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {}", served.token()));
        }
        let response = served
            .router()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("answers");
        let status = response.status();
        let csp = response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        (status, csp, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_report_page_may_run_the_widget_on_the_apps_own_scheme() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        let (status, csp, page) = get(&served, "/health/", true).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert!(page.contains("/.ledgeline-reporter/widget.js"), "{page}");
        assert!(
            csp.contains("script-src ledgeline-reporter://localhost/.mbr/ ledgeline-reporter://localhost/.ledgeline-reporter/;"),
            "{csp}"
        );
        assert!(!csp.contains("http://"), "{csp}");
        assert!(!csp.contains("ws://"), "{csp}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_served_without_the_token() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        for uri in ["/health/", "/api/folder", "/api/track"] {
            let (status, _, _) = get(&served, uri, false).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        }
        let (status, _, body) = get(&served, "/api/folder", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("Health"), "{body}");
    }

    /// What `GET /api/blocks/render-all`'s first block of `report` shows.
    async fn first_block(served: &Served, report: &str) -> String {
        let request = Request::builder()
            .method("POST")
            .uri("/api/blocks/render-all")
            .header(header::HOST, "localhost")
            .header(header::AUTHORIZATION, format!("Bearer {}", served.token()))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({"path": report, "width": 600}).to_string(),
            ))
            .expect("request");
        let response = served.router().oneshot(request).await.expect("answers");
        let bytes = response.into_body().collect().await.expect("body");
        String::from_utf8_lossy(&bytes.to_bytes()).into_owned()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refresh_applies_what_changed_and_nothing_twice() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        assert_eq!(served.refresh().await.kind, RefreshKind::Unchanged);
        let before = first_block(&served, "health.md").await;
        assert!(before.contains('3'), "{before}");

        let journal = dir.path().join("books/health.journal");
        std::fs::write(&journal, JOURNAL.replace("3 mi", "47 mi")).expect("write");
        let refreshed = served.refresh().await;
        assert_eq!(refreshed.kind, RefreshKind::Reloaded);
        assert_eq!(refreshed.changed, vec!["health.journal"]);
        let after = first_block(&served, "health.md").await;
        assert!(after.contains("47"), "{after}");
        assert_eq!(served.refresh().await.kind, RefreshKind::Unchanged);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_entry_logged_in_the_app_is_in_the_next_widget_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        let out = dir.path().join("widgets");
        let days = ["2026-06-11".to_string(), "2026-06-12".to_string()];
        let write = || {
            served
                .write_widget_files_as_of(&out, &days, "2026-06-11T08:00:00+00:00")
                .expect("writes")
        };
        let trackers = || std::fs::read_to_string(out.join("trackers.json")).expect("trackers");
        let first = write();
        assert_eq!(first.trackers, 1, "{first:?}");
        assert!(trackers().contains("\"value\":\"3 mi\""), "{}", trackers());

        let request = Request::builder()
            .method("POST")
            .uri("/api/track/log")
            .header(header::HOST, "localhost")
            .header(header::AUTHORIZATION, format!("Bearer {}", served.token()))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({"tracker": "fitness:run", "value": "2", "date": "2026-06-11"})
                    .to_string(),
            ))
            .expect("request");
        let response = served.router().oneshot(request).await.expect("answers");
        let status = response.status();
        let bytes = response.into_body().collect().await.expect("body");
        assert!(
            status.is_success(),
            "{}",
            String::from_utf8_lossy(&bytes.to_bytes())
        );
        // No refresh between: the app's own write is known already.
        assert!(!write().changed.is_empty());
        assert!(trackers().contains("\"value\":\"5 mi\""), "{}", trackers());

        // As of the local day: something for today and tomorrow.
        served.write_widget_files(&out).expect("writes");
        assert_eq!(trackers().matches("\"trackers\":[{").count(), 2);
    }

    /// Setup, a dashboard that draws without hledger, and today's steps in the
    /// widgets as they come in.
    #[tokio::test(flavor = "multi_thread")]
    async fn health_data_reaches_the_dashboard_and_the_widgets() {
        use health::{Feed, HealthBooks, Part, Row, Setup, Units};

        let dir = tempfile::tempdir().expect("tempdir");
        let books = dir.path().join("books");
        std::fs::create_dir_all(&books).expect("books");
        std::fs::write(books.join("main.journal"), JOURNAL).expect("journal");
        let books = books.canonicalize().expect("canonical");
        let main = VaultPath::new("main.journal").expect("path");
        let ours = HealthBooks::new(Arc::new(LocalVault::new(books.clone())), main.clone());
        // Relative dates in the dashboard's sources: the widget files are as
        // of these days, whatever today is.
        let days: Vec<String> = (1..=24).map(|d| format!("2026-12-{d:02}")).collect();
        let (today, tomorrow) = ("2026-12-24".to_string(), "2026-12-25".to_string());
        let part = |data: &str, metric: &str, value: f64| Part {
            data: data.into(),
            from: days[0].clone(),
            through: today.clone(),
            rows: days
                .iter()
                .map(|day| Row {
                    metric: metric.into(),
                    day: day.clone(),
                    start: None,
                    value,
                    note: String::new(),
                })
                .collect(),
        };
        let parts = [
            part("steps", "steps", 8421.0),
            part("exercise", "exercise", 31.0),
            part("sleep", "sleep:core", 7.25),
            part("workouts", "workout:running:time", 30.0),
            part("resting_hr", "resting_hr", 54.0),
        ];
        ours.set_up(
            &Setup {
                folder: "health".into(),
                journal: "main.journal".into(),
                data: parts.iter().map(|p| p.data.clone()).collect(),
                units: Units::Us,
                start: days[0].clone(),
                steps_goal: Some(10_000),
                exercise_goal: Some(30),
                writer: "iPhone".into(),
                feed: Feed::Include,
            },
            &parts,
        )
        .expect("set up");

        let served = {
            let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
            Served::open(
                Arc::new(LocalVault::new(books)),
                Some(&main),
                dirs(dir.path()),
                None,
                None,
            )
            .expect("opens")
        };
        let out = dir.path().join("widgets");
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(out.join(name)).expect(name)).expect("JSON")
        };
        let write = || {
            served
                .write_widget_files_as_of(&out, &[today.clone(), tomorrow.clone()], "now")
                .expect("writes")
        };
        write();
        let index = read("index.json");
        let report = &index["reports"][0];
        assert_eq!(report["path"], "health/health.md");
        let blocks = report["blocks"].as_array().expect("blocks");
        assert_eq!(blocks.len(), 7, "{index}");
        for block in blocks {
            let block = read(block["file"].as_str().expect("a widget can draw it"));
            let shown = &block["days"][0];
            assert_eq!(shown["problem"], serde_json::Value::Null, "{block}");
            assert!(!shown["figures"].as_array().expect("figures").is_empty());
        }
        let steps = |day: usize| {
            read("trackers.json")["days"][day]["trackers"]
                .as_array()
                .expect("trackers")
                .iter()
                .find(|t| t["account"] == "health:steps")
                .expect("steps")
                .clone()
        };
        let shown = steps(0);
        assert_eq!(shown["value"], "8,421 steps");
        assert_eq!(shown["goal"]["plain"], "10000");
        assert_eq!(shown["goal"]["words"], "1,579 steps to go");
        assert_eq!(
            steps(1)["value"],
            serde_json::Value::Null,
            "tomorrow starts at 0"
        );

        let mut now = part("steps", "steps", 8421.0);
        now.rows.last_mut().expect("today").value = 10_250.0;
        ours.write("iPhone", &[now]).expect("writes");
        assert_eq!(served.refresh().await.kind, RefreshKind::Reloaded);
        write();
        assert_eq!(steps(0)["value"], "10,250 steps");
        assert_eq!(steps(0)["goal"]["met"], true);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_that_keeps_size_and_time_is_still_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        let before = first_block(&served, "health.md").await;
        let journal = dir.path().join("books/health.journal");
        let modified = std::fs::metadata(&journal)
            .and_then(|m| m.modified())
            .expect("modified");
        std::fs::write(&journal, JOURNAL.replace("3 mi", "8 mi")).expect("write");
        std::fs::File::options()
            .write(true)
            .open(&journal)
            .and_then(|f| f.set_modified(modified))
            .expect("set time");
        assert_eq!(served.refresh().await.changed, vec!["health.journal"]);
        assert_ne!(first_block(&served, "health.md").await, before);
    }

    // A report whose journal is still downloading, or isn't there, says so in
    // its own blocks; the folder opens and the other reports work.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_journal_only_affects_its_own_report() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = MemVault::new()
            .deferring_downloads()
            .with_file("health.md", REPORT)
            .with_file("health.journal", JOURNAL)
            .with_file("away.md", REPORT.replace("health.journal", "away.journal"))
            .with_file("away.journal", JOURNAL)
            .with_file("gone.md", REPORT.replace("health.journal", "gone.journal"));
        vault.set_availability("away.journal", Availability::NotDownloaded);
        let vault = Arc::new(vault);
        let served = {
            let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
            Served::open(
                Arc::clone(&vault) as Arc<dyn Vault>,
                None,
                dirs(dir.path()),
                None,
                None,
            )
            .expect("opens")
        };
        assert_eq!(served.downloading(), vec!["away.journal"]);
        let fine = first_block(&served, "health.md").await;
        assert!(
            fine.contains("fitness:run") || fine.contains("mi"),
            "{fine}"
        );
        let away = first_block(&served, "away.md").await;
        assert!(
            away.contains("could not read away.journal: the file is not downloaded"),
            "{away}"
        );
        let gone = first_block(&served, "gone.md").await;
        assert!(gone.contains("gone.journal"), "{gone}");

        let pending = served.refresh().await;
        assert_eq!(pending.kind, RefreshKind::Pending);
        assert_eq!(pending.not_downloaded, vec!["away.journal"]);

        vault.set_availability("away.journal", Availability::Local);
        let arrived = served.refresh().await;
        assert_eq!(arrived.kind, RefreshKind::Reloaded);
        assert_eq!(arrived.changed, vec!["away.journal"]);
        let away = first_block(&served, "away.md").await;
        assert!(!away.contains("not downloaded"), "{away}");
        assert!(served.downloading().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn widgets_keep_a_report_the_device_let_go_of() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = format!(
            "{}\nValue\n```\n",
            REPORT.trim_end().trim_end_matches("```")
        );
        let vault = MemVault::new()
            .deferring_downloads()
            .with_file("health.md", report)
            .with_file("health.journal", JOURNAL);
        let vault = Arc::new(vault);
        let served = {
            let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
            Served::open(
                Arc::clone(&vault) as Arc<dyn Vault>,
                None,
                dirs(dir.path()),
                None,
                None,
            )
            .expect("opens")
        };
        let out = dir.path().join("widgets");
        let first = served.write_widget_files(&out).expect("writes");
        assert_eq!((first.blocks, first.trackers), (1, 1), "{first:?}");

        vault.set_availability("health.md", Availability::NotDownloaded);
        served.refresh().await;
        assert_eq!(served.downloading(), vec!["health.md"]);
        let kept = served.write_widget_files(&out).expect("writes");
        assert_eq!(kept.blocks, 1, "{kept:?}");
    }

    // A background refresh opens the books anew: what it can't read yet must
    // not replace what the widgets have.
    #[tokio::test(flavor = "multi_thread")]
    async fn widgets_keep_what_a_journal_still_downloading_showed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let with_value = |journal: &str| {
            let report = REPORT.replace("health.journal", journal);
            format!(
                "{}\nValue\n```\n",
                report.trim_end().trim_end_matches("```")
            )
        };
        let vault = Arc::new(
            MemVault::new()
                .deferring_downloads()
                .with_file("health.md", with_value("health.journal"))
                .with_file("health.journal", JOURNAL)
                .with_file("other.md", with_value("other.journal"))
                .with_file("other.journal", JOURNAL.replace("run", "swim")),
        );
        let open = || {
            let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
            Served::open(
                Arc::clone(&vault) as Arc<dyn Vault>,
                None,
                dirs(dir.path()),
                None,
                None,
            )
            .expect("opens")
        };
        let out = dir.path().join("widgets");
        let days = ["2026-06-10".to_string(), "2026-06-11".to_string()];
        let write = |served: &Served, days: &[String]| {
            served
                .write_widget_files_as_of(&out, days, "2026-06-10T08:00:00Z")
                .expect("writes")
        };
        let read = || {
            std::fs::read_dir(&out)
                .expect("out")
                .map(|entry| std::fs::read_to_string(entry.expect("entry").path()).expect("reads"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let first = write(&open(), &days);
        assert_eq!((first.blocks, first.trackers), (2, 2), "{first:?}");
        assert!(!read().contains("not downloaded"));

        vault.set_availability("health.journal", Availability::NotDownloaded);
        vault.modify_externally(
            "other.journal",
            JOURNAL.replace("run", "swim").replace("3 mi", "7 mi"),
        );
        let served = open();
        served.refresh().await;
        let next = write(&served, &days);
        assert_eq!((next.blocks, next.trackers), (2, 2), "{next:?}");
        let files = read();
        assert!(files.contains("\"account\":\"fitness:run\""), "{files}");
        // The other journal's are up to date.
        assert!(files.contains("7 mi"), "{files}");
        // Only why, for whoever asks: no block says so.
        assert_eq!(files.matches("not downloaded").count(), 1, "{files}");

        // A broken journal is news.
        vault.set_availability("health.journal", Availability::Local);
        vault.modify_externally("health.journal", "2026-06-10 x\n    a  1\n");
        let served = open();
        served.refresh().await;
        assert_eq!(write(&served, &days).trackers, 1);
    }

    // A build that can run hledger asks it instead.
    #[cfg(not(feature = "hledger"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_report_only_hledger_can_compute_says_so_in_the_devices_words() {
        let dir = tempfile::tempdir().expect("tempdir");
        let served = served(dir.path());
        std::fs::write(
            dir.path().join("books/odd.md"),
            REPORT.replace("bal fitness -W", "bal inacct:fitness"),
        )
        .expect("write");
        served.refresh().await;
        let odd = first_block(&served, "odd.md").await;
        assert!(odd.contains("can't be shown on this device yet"), "{odd}");
    }
}
