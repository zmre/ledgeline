//! The invoicer served in-process, for the iOS app (the `mobile`
//! feature; `invoicer-ffi` is the only user).
//!
//! [`Served`] is the desktop server's router and state with nothing that
//! listens or watches: `/api` (bearer token required), the SPA under
//! `/app`, MBR's pages at the root behind the same gate, exactly as the
//! desktop serves them. The app's scheme handler runs every request
//! through [`Served::router`]; [`Served::refresh`] stands in for the watcher.
//! The native side (PDF, Share…, the pickers) is the desktop's
//! [`Native`] trait, implemented by the iOS crate over its Swift host.
//!
//! **Access**: the token is required as on the desktop
//! ([`ledgeline_shell::security::Security::in_process`]: no Host guard, since
//! there is no socket to rebind). WebKit keeps no cookies a custom scheme
//! sets, so the scheme handler adds `Authorization: Bearer` to every request
//! of this app's web view; MBR's gate already accepts it.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_shell::AppDirs;
use ledgeline_shell::security::{self, AccessToken, Security};

use crate::app::books::{OpenBooks, OpenFailure};
use crate::app::refresh::opening_not_downloaded;
use crate::app::{APP, AppState, Unopened, router};

pub use crate::app::native::{
    Anchor, Capabilities, Native, NativeRequest, PrintJob, Printed, Reply,
};
pub use crate::app::refresh::{RefreshKind, Refreshed};
/// MBR's `[pdf]` settings, which a [`PrintJob`] carries.
pub use mbr_core::pdf_config;
/// The classification MBR's own vault takes for not-downloaded files
/// ([`Served::open`]'s `mbr_probe`).
pub use mbr_core::vault::{Availability as MbrAvailability, AvailabilityProbe as MbrProbe};

/// The origin the app loads the SPA from: its pages get the token
/// ([`Served::token_init_script`]) only there.
pub const ORIGIN: &str = "ledgeline-invoicer://localhost";

/// One open books folder, served in-process. See the [module docs](self).
pub struct Served {
    state: AppState,
    router: Router,
    token: AccessToken,
    vault: Arc<dyn Vault>,
    main: VaultPath,
    mbr_probe: Option<MbrProbe>,
}

impl Served {
    /// Open the books whose main journal is `main` in `vault` (the app's
    /// vault over the granted folder), copy in the starter templates the
    /// invoices name and reconcile every sent invoice, as the desktop does
    /// on open. Books whose `ledgeline.toml` keeps them from opening are
    /// still served, as on the desktop: every route says why, the Settings
    /// page shows the problem, and a [`Self::refresh`] tries again.
    ///
    /// - `app_dirs`: where the app-wide stores live (`ui-prefs.toml`).
    /// - `native`: the app's [`Native`] side; `None` answers the PDF, Share…
    ///   and picker routes `503`, as a server-only build does.
    /// - `mbr_probe`: how MBR's own vault tells a not-downloaded file.
    ///
    /// Must run inside a tokio runtime (MBR spawns its scan on it), on a
    /// thread that may block (the books are read).
    ///
    /// A note, template, catalog or time file that is not downloaded does
    /// not keep the books from opening: it is missing from them until
    /// a refresh finds it downloaded, its download is requested now, and
    /// [`Self::downloading`] names it. `ledgeline.toml` and MBR's `.mbr/`
    /// do, as the journal does: the books would open wrong without them.
    ///
    /// # Errors
    /// Why the books can't be opened; with the files that weren't downloaded
    /// when that is why (their downloads requested).
    pub fn open(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        app_dirs: AppDirs,
        native: Option<Arc<dyn Native>>,
        mbr_probe: Option<MbrProbe>,
    ) -> Result<Self, OpenRefused> {
        let (books, unopened) = match open_books(&vault, &main, mbr_probe, &app_dirs) {
            Ok(books) => (Some(books), None),
            Err(failure) => {
                let waiting = opening_not_downloaded(&*vault);
                if !waiting.is_empty() {
                    vault.request_download(&waiting);
                    return Err(OpenRefused {
                        message: failure.message,
                        not_downloaded: waiting.iter().map(ToString::to_string).collect(),
                    });
                }
                let OpenFailure {
                    message,
                    in_settings: Some(problem),
                } = failure
                else {
                    return Err(OpenRefused::because(failure.message));
                };
                eprintln!("{}: the books didn't open: {message}", APP.log_prefix);
                (
                    None,
                    Some(Unopened {
                        journal: vault.key(&main),
                        problem,
                    }),
                )
            }
        };
        let state = AppState::with_native(books, app_dirs, native);
        if let Some(unopened) = unopened {
            state.set_unopened(unopened);
        }
        let token = AccessToken::generate().map_err(|e| OpenRefused::because(e.to_string()))?;
        // No port: the gate's cookie is named for port 0, and never stored
        // anyway.
        let router = router(
            state.clone(),
            Security::in_process(token.clone()),
            token.clone(),
            0,
        );
        Ok(Self {
            state,
            router,
            token,
            vault,
            main,
            mbr_probe,
        })
    }

    /// The whole router: hand it each request, in origin-form.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// The bearer token every `/api` request and MBR page needs. Per open
    /// books, never persisted.
    #[must_use]
    pub fn token(&self) -> &str {
        self.token.as_str()
    }

    /// The document-start script that hands the token to the SPA on
    /// `origin` (and on no other page: not MBR's, though they share it).
    #[must_use]
    pub fn token_init_script(&self, origin: &str) -> String {
        security::token_init_script(&APP, origin, &self.token)
    }

    /// The books' name as the SPA's sidebar shows it: the journal's title,
    /// else its file name, else "Books".
    #[must_use]
    pub fn books_name(&self) -> String {
        let title = self.state.books().and_then(|books| {
            ledgeline_core::title::journal_title(books.session().journal())
                .map(|title| title.trim().to_string())
                .filter(|title| !title.is_empty())
        });
        title
            .or_else(|| self.main.file_name().map(str::to_string))
            .unwrap_or_else(|| "Books".to_string())
    }

    /// The books' files not on the device yet, relative to the books
    /// folder: listed, needed, their downloads requested, and not in the
    /// books until a [`Self::refresh`] finds them downloaded.
    #[must_use]
    pub fn downloading(&self) -> Vec<String> {
        self.state
            .books()
            .map(|books| {
                books
                    .downloading()
                    .iter()
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pick up what changed in the books folder (see
    /// [`crate::app::refresh`]'s docs): on foreground, pull-to-refresh, and
    /// after the app's own writes. Books that didn't open because of their
    /// `ledgeline.toml` are opened again. Must run inside the tokio runtime.
    pub async fn refresh(&self) -> Refreshed {
        if let Some(books) = self.state.books() {
            return books.refresh().await;
        }
        let vault = Arc::clone(&self.vault);
        let main = self.main.clone();
        let probe = self.mbr_probe;
        let app_dirs = self.state.app_dirs().clone();
        let reopened =
            tokio::task::spawn_blocking(move || open_books(&vault, &main, probe, &app_dirs))
                .await
                .unwrap_or_else(|e| Err(OpenFailure::other(format!("the refresh failed: {e}"))));
        let mut refreshed = Refreshed {
            kind: RefreshKind::Reloaded,
            changed: Vec::new(),
            not_downloaded: Vec::new(),
            problem: None,
            mbr_changed: true,
        };
        match reopened {
            Ok(books) => self.state.replace_books(books),
            Err(failure) => {
                let waiting = opening_not_downloaded(&*self.vault);
                if !waiting.is_empty() {
                    // Not a problem in the settings: they aren't here yet.
                    self.vault.request_download(&waiting);
                    refreshed.kind = RefreshKind::Pending;
                    refreshed.not_downloaded = waiting.iter().map(ToString::to_string).collect();
                    refreshed.mbr_changed = false;
                    return refreshed;
                }
                if let Some(problem) = failure.in_settings {
                    self.state.set_unopened(Unopened {
                        journal: self.vault.key(&self.main),
                        problem,
                    });
                }
                refreshed.kind = RefreshKind::Failed;
                refreshed.problem = Some(failure.message);
                refreshed.mbr_changed = false;
            }
        }
        refreshed
    }

    /// The books folder (canonical).
    #[must_use]
    pub fn root(&self) -> &Path {
        self.vault.root()
    }
}

/// Why [`Served::open`] refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRefused {
    /// Why, in words.
    pub message: String,
    /// The files that kept the books from opening because they are not
    /// downloaded (`ledgeline.toml`, `.mbr/`), relative to the books folder;
    /// their downloads are requested. Empty for any other failure.
    pub not_downloaded: Vec<String>,
}

impl OpenRefused {
    fn because(message: String) -> Self {
        Self {
            message,
            not_downloaded: Vec::new(),
        }
    }
}

impl std::fmt::Display for OpenRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// [`OpenBooks::open_in`], then what the desktop does once the books open:
/// copy in the starters the invoices name, reconcile every sent invoice.
fn open_books(
    vault: &Arc<dyn Vault>,
    main: &VaultPath,
    mbr_probe: Option<MbrProbe>,
    app_dirs: &AppDirs,
) -> Result<Arc<OpenBooks>, OpenFailure> {
    let books = OpenBooks::open_in(Arc::clone(vault), main.clone(), mbr_probe)?;
    books.use_matching(app_dirs);
    books.install_starters();
    books.reconcile_all();
    Ok(Arc::new(books))
}
