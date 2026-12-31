//! `--server`: the headless server, for e2e and scripting. The same router
//! and posture as the window's, on a fixed port ([`DEFAULT_SERVER_PORT`]),
//! printing the token the way Ledgeline's `--server` does.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::{BooksEvent, BooksHost as _, Launch, ProtectedBooks};
use ledgeline_shell::security::{self, ProcessToken, SecurityPlan};
use ledgeline_shell::update_check::UpdateChecker;

use super::books::OpenFailure;
use super::native::Native;
use super::{
    APP, AppArgs, AppState, DEFAULT_SERVER_PORT, SPA_BASE, Unopened, protected_books, router, watch,
};

/// Mint the token and decide the bind posture (Ledgeline's SEC-9): a
/// loopback bind gets the token and a Host guard pinned to the port; any
/// other bind is refused unless the token was chosen through
/// `$LEDGELINE_INVOICER_TOKEN`, and then the Host guard is off.
///
/// # Errors
/// A refused bind, a malformed token or `--allow-origin`.
pub(crate) fn plan_security(args: &AppArgs) -> Result<(ProcessToken, SecurityPlan), String> {
    let process_token =
        security::token_from_env_or_random(APP.token_env).map_err(|e| e.to_string())?;
    let plan = SecurityPlan::new(
        process_token.token.clone(),
        &args.host,
        args.allow_origin.clone(),
    );
    if !plan.is_loopback() {
        if !process_token.from_env {
            return Err(format!(
                "refusing to bind {}: that is not a loopback address, and this server publishes \
                 your books for reading and writing. Bind 127.0.0.1 instead, or set ${} to a \
                 token you have chosen and pass it on every request.",
                args.host, APP.token_env
            ));
        }
        eprintln!(
            "{}: WARNING: binding {}, which is not loopback; the Host check is off.",
            APP.log_prefix, args.host
        );
    }
    plan.build(args.port.unwrap_or(0))
        .map_err(|e| e.to_string())?;
    if !args.allow_origin.is_empty() {
        eprintln!(
            "{}: allowing cross-origin API access from: {}",
            APP.log_prefix,
            args.allow_origin.join(", ")
        );
    }
    Ok((process_token, plan))
}

/// Serve until Ctrl-C or SIGTERM.
///
/// In a desktop build (`gui`) the main thread runs a windowless tao event
/// loop beside the server (no Dock icon), so `POST /api/invoices/{num}/pdf`
/// can print, as the e2e suite does. Where the platform can't
/// print (Linux with no display), or in a server-only build, the server
/// runs alone and the PDF routes answer `503`.
pub(crate) fn run(args: &AppArgs, app_dirs: AppDirs) -> Result<(), String> {
    let (process_token, plan) = plan_security(args)?;
    let launch = Launch::new(args.journal.clone(), &app_dirs);
    if launch == Launch::Nothing {
        return Err(
            "no journal: pass one (ledgeline-invoicer --server books.journal) or set \
             $LEDGELINE_FIXTURE"
                .to_string(),
        );
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("building the async runtime: {e}"))?;
    let setup = Setup {
        launch,
        host: args.host.clone(),
        port: args.port.unwrap_or(DEFAULT_SERVER_PORT),
        plan,
        process_token,
        app_dirs,
    };
    #[cfg(feature = "gui")]
    match ::mbr::pdf_export::preflight() {
        Ok(()) => return export_loop::run(runtime, setup),
        Err(error) => eprintln!(
            "{}: PDF export is off: {}",
            APP.log_prefix,
            super::desktop::report(&error)
        ),
    }
    runtime.block_on(serve(setup, None))
}

/// What the server needs, owned (it runs as a spawned task).
struct Setup {
    launch: Launch,
    host: String,
    port: u16,
    plan: SecurityPlan,
    process_token: ProcessToken,
    app_dirs: AppDirs,
}

/// The server itself, until a shutdown signal.
async fn serve(setup: Setup, native: Option<Arc<dyn Native>>) -> Result<(), String> {
    let Setup {
        launch,
        host,
        port,
        plan,
        process_token,
        app_dirs,
    } = setup;
    // Books whose `ledgeline.toml` keeps them from opening are still
    // served: every route answers `409` saying why, and the Settings page
    // reads the file and shows the problem.
    let runtime = tokio::runtime::Handle::current();
    let (books, unopened) = match &launch {
        Launch::Journal(journal) => {
            match protected_books::open(&runtime, journal, &app_dirs, false) {
                Ok(books) => (Some(books), None),
                Err(OpenFailure {
                    message,
                    in_settings: Some(problem),
                }) => {
                    eprintln!("{}: the books didn't open: {message}", APP.log_prefix);
                    (
                        None,
                        Some(Unopened {
                            journal: journal.clone(),
                            problem,
                        }),
                    )
                }
                Err(failure) => return Err(failure.message),
            }
        }
        // The unlock page opens them.
        _ => (None, None),
    };
    let protected = protected_books_of(&plan, &app_dirs);
    // Never recorded in recents: `--server` runs over fixtures (e2e).
    let state = AppState::with_native(books.clone(), app_dirs, native)
        .with_update_checker(UpdateChecker::for_this_install(env!("CARGO_PKG_VERSION")))
        .with_protected_books(protected, runtime, false);
    // No sweep for the e2e harness: a test run must not delete anything from
    // the real temp folder.
    crate::pdf::own_temp_pdfs(
        state.protected(),
        state.app_dirs(),
        !state.ui_prefs().is_browser(),
    );
    if let Some(unopened) = unopened {
        state.set_unopened(unopened);
    }
    // One check for a newer release, only when the user said yes
    // (`checkForUpdates = "on"`) and this isn't a nix install. Unavailable
    // with browser-kept prefs (e2e).
    tokio::spawn(super::api::run_update_check(state.clone()));
    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("binding {addr}: {e}"))?;
    let bound = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let security = plan.build(bound).map_err(|e| e.to_string())?;
    let token = process_token.token.as_str();
    println!(
        "{prefix} listening on http://{host}:{bound}/ (journal: {journal})\n\
         {prefix}: open http://{host}:{bound}{SPA_BASE}/#token={token} in a browser\n\
         {prefix}: access token: {token}\n\
         {prefix}: send it as `Authorization: Bearer <token>` on every /api request{origin}",
        prefix = APP.log_prefix,
        journal = books.as_ref().map_or_else(
            || match &launch {
                Launch::Journal(path) | Launch::Protected(path) | Launch::Away(path) => {
                    path.display()
                }
                Launch::Nothing => Path::new("none").display(),
            },
            |b| b.journal().display()
        ),
        origin = if process_token.from_env {
            format!(" (from ${})", APP.token_env)
        } else {
            format!(" (set ${} to choose it yourself)", APP.token_env)
        },
    );
    // Off the async workers: it may wait for a tool.
    let starting = state.clone();
    tokio::task::spawn_blocking(move || begin(&starting, &launch))
        .await
        .map_err(|error| format!("opening the books: {error}"))?;
    let app = router(state, security, process_token.token.clone(), bound);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            shutdown_signal().await;
            // Now, not after the drain, which waits for every open page's
            // event stream.
            crate::pdf::remove_temp_pdfs();
        })
        .await
        .map_err(|e| format!("serving HTTP: {e}"))
}

/// Books in protected files, unless anybody but this computer can reach the
/// server: they could then open them too.
pub(super) fn protected_books_of(plan: &SecurityPlan, app_dirs: &AppDirs) -> ProtectedBooks {
    if plan.is_loopback() {
        ProtectedBooks::for_app(&APP, app_dirs)
    } else {
        ProtectedBooks::unavailable()
    }
}

/// Watch the books this server has open, now and after each unlock.
fn begin(state: &AppState, launch: &Launch) {
    // Held by the listener, so for as long as the server runs.
    let watcher = Mutex::new(None);
    let following = state.clone();
    let follow = move |event: BooksEvent| {
        let mut watcher = watcher.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            BooksEvent::Opened(_) => {
                // The old one first: it holds the old books.
                *watcher = None;
                *watcher = following.books().and_then(|books| {
                    watch::spawn(books)
                        .inspect_err(|error| {
                            eprintln!("{}: live reconcile disabled: {error}", APP.log_prefix);
                        })
                        .ok()
                });
            }
            BooksEvent::Closed => *watcher = None,
            BooksEvent::Changed | BooksEvent::OpenOther => {}
        }
    };
    let protected = state.protected();
    if let Launch::Journal(journal) = launch {
        // Open already.
        match protected.begin(state, launch) {
            Ok(_) => follow(BooksEvent::Opened(journal.clone())),
            Err(message) => eprintln!("{}: {message}", APP.log_prefix),
        }
        protected.listen_headless(follow);
    } else {
        protected.listen_headless(follow);
        if let Err(message) = protected.begin(state, launch) {
            eprintln!("{}: {message}", APP.log_prefix);
        }
    }
    protected.lock_abandoned();
}

#[cfg(feature = "gui")]
mod export_loop {
    //! `--server`'s windowless event loop (desktop builds): the server on
    //! the runtime, PDF exports on this thread, out when the server stops.

    use std::sync::Arc;

    use ::mbr::pdf_export;
    use tao::event::Event;
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn as _;

    use super::super::desktop::{self, DesktopHost, LoopNative, NativeEvent};
    use super::super::native::Native;
    use super::{Setup, serve};

    enum HostEvent {
        Native(NativeEvent),
        Stopped(Result<(), String>),
    }

    pub(super) fn run(runtime: tokio::runtime::Runtime, setup: Setup) -> Result<(), String> {
        let mut event_loop = EventLoopBuilder::<HostEvent>::with_user_event().build();
        pdf_export::configure_cli_event_loop(&mut event_loop);
        let native: Arc<dyn Native> = Arc::new(LoopNative::new(
            event_loop.create_proxy(),
            HostEvent::Native,
            desktop::capabilities(false),
        ));
        let mut host = DesktopHost::new(
            desktop::export_sink(event_loop.create_proxy(), HostEvent::Native),
            &setup.app_dirs,
        );
        let stopped = event_loop.create_proxy();
        runtime.spawn(async move {
            let result = serve(setup, Some(native)).await;
            let _ = stopped.send_event(HostEvent::Stopped(result));
        });
        let mut outcome = Ok(());
        event_loop.run_return(|event, target, control_flow| {
            *control_flow = ControlFlow::Wait;
            match event {
                Event::UserEvent(HostEvent::Native(event)) => host.handle(target, event, None),
                Event::UserEvent(HostEvent::Stopped(result)) => {
                    outcome = result;
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
        drop(host);
        runtime.shutdown_timeout(std::time::Duration::from_secs(2));
        outcome
    }
}

/// Resolve on Ctrl-C or (Unix) SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    println!("{}: received shutdown signal, draining", APP.log_prefix);
}
