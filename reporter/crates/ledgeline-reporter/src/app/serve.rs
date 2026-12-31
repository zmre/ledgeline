//! `--server`: the headless server, for e2e and scripting. The same router
//! and posture as the window's, on a fixed port ([`DEFAULT_SERVER_PORT`]),
//! printing the token the way Ledgeline's `--server` does.
//!
//! In a desktop build the main thread runs a windowless tao event loop
//! beside the server, so `POST /api/export/pdf` can print (as the e2e suite
//! asks). Where the platform can't print (Linux with no display) or in a
//! server-only build, the server runs alone and that route answers `503`.

use std::path::PathBuf;
use std::sync::Arc;

use ledgeline_shell::AppDirs;
use ledgeline_shell::locked_books::{BooksEvent, BooksHost as _, Launch, ProtectedBooks};
use ledgeline_shell::security::{self, ProcessToken, SecurityPlan};
use ledgeline_shell::update_check::UpdateChecker;

use super::folder::Target;
use super::native::Native;
use super::{APP, AppState, DEFAULT_SERVER_PORT, SPA_BASE, router};
use crate::AppCli;

/// Mint the token and decide the bind posture (Ledgeline's SEC-9): a
/// loopback bind gets the token and a Host guard pinned to the port; any
/// other bind is refused unless the token was chosen through
/// `$LEDGELINE_REPORTER_TOKEN`, and then the Host guard is off.
///
/// # Errors
/// A refused bind, a malformed token or `--allow-origin`.
pub(crate) fn plan_security(args: &AppCli) -> Result<(ProcessToken, SecurityPlan), String> {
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
                 your books for reading. Bind 127.0.0.1 instead, or set ${} to a token you have \
                 chosen and pass it on every request.",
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

/// What the server needs, owned (it runs as a spawned task).
struct Setup {
    launch: Launch,
    host: String,
    port: u16,
    plan: SecurityPlan,
    process_token: ProcessToken,
    app_dirs: AppDirs,
    extra_origins: Vec<String>,
}

/// Serve until Ctrl-C or SIGTERM.
pub(crate) fn run(args: &AppCli, app_dirs: AppDirs) -> Result<(), String> {
    let (process_token, plan) = plan_security(args)?;
    let path = args.path.clone().ok_or_else(|| {
        "no folder: pass one (ledgeline-reporter --server reports/) or a journal".to_string()
    })?;
    let launch = Launch::new(Some(path), &app_dirs);
    if let Launch::Journal(path) = &launch {
        Target::of(path)?;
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
        extra_origins: args.allow_origin.clone(),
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

/// The server itself, until a shutdown signal.
async fn serve(setup: Setup, native: Option<Arc<dyn Native>>) -> Result<(), String> {
    let Setup {
        launch,
        host,
        port,
        plan,
        process_token,
        app_dirs,
        extra_origins,
    } = setup;
    let protected = protected_books_of(&plan, &app_dirs);
    let state = AppState::new(app_dirs, native, false)
        .with_update_checker(UpdateChecker::for_this_install(env!("CARGO_PKG_VERSION")))
        .with_protected_books(protected, tokio::runtime::Handle::current());
    let folder = {
        let state = state.clone();
        tokio::task::spawn_blocking(move || begin(&state, &launch))
            .await
            .map_err(|e| e.to_string())??
    };
    // The auto sync loop, and what an earlier run's left in the temp folder.
    #[cfg(feature = "sync")]
    {
        super::sync::sweep_abandoned(&state);
        super::sync::spawn(&state, &tokio::runtime::Handle::current());
    }
    // One check for a newer release, only when the user said yes
    // (`checkForUpdates = "on"`) and this isn't a nix install. Unavailable
    // with browser-kept prefs (e2e).
    tokio::spawn(super::update::run_at_startup(state.clone()));
    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("binding {addr}: {e}"))?;
    let bound = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let security = plan.build(bound).map_err(|e| e.to_string())?;
    let token = process_token.token.as_str();
    println!(
        "{prefix} listening on http://{host}:{bound}/ (folder: {folder})\n\
         {prefix}: open http://{host}:{bound}{SPA_BASE}/#token={token} in a browser\n\
         {prefix}: access token: {token}\n\
         {prefix}: send it as `Authorization: Bearer <token>` on every /api request{origin}",
        prefix = APP.log_prefix,
        folder = folder.display(),
        origin = if process_token.from_env {
            format!(" (from ${})", APP.token_env)
        } else {
            format!(" (set ${} to choose it yourself)", APP.token_env)
        },
    );
    let closing = state.clone();
    let app = router(
        state,
        security,
        process_token.token.clone(),
        bound,
        extra_origins,
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            // Now, not after the drain, which waits for every open page's
            // event stream. A sync cut short here has imported nothing from
            // the file it lost, and the next one fetches it again.
            #[cfg(feature = "sync")]
            closing.sync().close_staging();
            #[cfg(not(feature = "sync"))]
            drop(closing);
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

/// Open what the server was started with, or have the unlock page ask for its
/// password. Answers with the folder, or the file.
fn begin(state: &AppState, launch: &Launch) -> Result<PathBuf, String> {
    let protected = state.protected();
    let following = state.clone();
    protected.listen_headless(move |event| {
        if let BooksEvent::Opened(main) = event {
            following.remember(&main);
        }
    });
    let folder = match launch {
        Launch::Journal(path) => state.open(&Target::of(path)?)?.root().to_path_buf(),
        Launch::Protected(path) | Launch::Away(path) => {
            if let Err(message) = protected.begin(state, launch) {
                eprintln!("{}: {message}", APP.log_prefix);
            }
            path.clone()
        }
        Launch::Nothing => PathBuf::from("none"),
    };
    protected.lock_abandoned();
    Ok(folder)
}

#[cfg(feature = "gui")]
mod export_loop {
    //! `--server`'s windowless event loop (desktop builds): the server on the
    //! runtime, PDF exports on this thread, out when the server stops.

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
                Event::UserEvent(HostEvent::Native(event)) => host.handle(target, event),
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
