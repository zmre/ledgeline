//! `export FILE.md --pdf OUT.pdf`: the report printed as the
//! app prints it, in the document view, through MBR's webview export. Desktop
//! builds only. A private server on an ephemeral loopback port serves the
//! page to a hidden webview on this process's tao loop, then everything
//! stops.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use crate::session::find_root;
use crate::{ExportArgs, PROBLEMS, usage};

use super::folder::Target;
use super::mbr::MbrGate;
use super::native::{Native, Printed};
use super::storage::Storage;
use super::{AppState, Follow};

/// Run `export --pdf`.
pub(crate) fn run_cli(args: &ExportArgs, pdf: &Path) -> ExitCode {
    let file = match std::fs::canonicalize(&args.file) {
        Ok(file) if file.is_file() => file,
        Ok(_) => return usage(&format!("{} is not a file", args.file.display())),
        Err(error) => return usage(&format!("{}: {error}", args.file.display())),
    };
    let root = match &args.root {
        Some(root) => match std::fs::canonicalize(root) {
            Ok(dir) if dir.is_dir() => dir,
            _ => return usage(&format!("{} is not a folder", root.display())),
        },
        None => find_root(file.parent().unwrap_or(Path::new("."))),
    };
    let Ok(report) = ledgeline_core::vault::VaultPath::from_absolute(&root, &file) else {
        return usage("the report is not inside --root");
    };
    let output = if pdf.is_absolute() {
        pdf.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(dir) => dir.join(pdf),
            Err(error) => return usage(&format!("the current folder: {error}")),
        }
    };
    if !output.parent().is_some_and(Path::is_dir) {
        return usage(&format!("{}: its folder doesn't exist", pdf.display()));
    }
    match export(&root, &report, &output) {
        Ok(printed) => {
            for warning in &printed.warnings {
                eprintln!("warning: {warning}");
            }
            eprintln!("wrote {} ({} bytes)", output.display(), printed.bytes);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(PROBLEMS)
        }
    }
}

/// Serve `root` privately and print `report` to `output`.
fn export(
    root: &Path,
    report: &ledgeline_core::vault::VaultPath,
    output: &Path,
) -> Result<Printed, String> {
    use ::mbr::pdf_export;
    use ledgeline_shell::security::{AccessToken, Security};
    use tao::event::Event;
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::run_return::EventLoopExtRunReturn as _;

    use super::desktop::{self, DesktopHost, LoopNative, NativeEvent};

    enum CliEvent {
        Native(NativeEvent),
        Done(Result<Printed, String>),
    }

    pdf_export::preflight().map_err(|e| desktop::report(&e))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("building the async runtime: {e}"))?;
    let token = AccessToken::generate().map_err(|e| e.to_string())?;
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|e| format!("binding the export's server: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let gate = Arc::new(MbrGate::new(token.clone(), port, Vec::new()).map_err(|e| e.to_string())?);

    let mut event_loop = EventLoopBuilder::<CliEvent>::with_user_event().build();
    pdf_export::configure_cli_event_loop(&mut event_loop);
    let native = Arc::new(LoopNative::new(
        event_loop.create_proxy(),
        CliEvent::Native,
        desktop::capabilities(false),
    ));
    let app_dirs = ledgeline_shell::AppDirs::from_env();
    let mut host = DesktopHost::new(
        desktop::export_sink(event_loop.create_proxy(), CliEvent::Native),
        &app_dirs,
    );
    let state = AppState::new(
        app_dirs,
        Some(Arc::clone(&native) as Arc<dyn Native>),
        false,
    );
    let folder = {
        let _entered = runtime.enter();
        let target = Target {
            root: root.to_path_buf(),
            journal: None,
        };
        let storage = Storage::Disk(target.root.clone());
        state.open_in(&target, storage, Follow::Nothing)?
    };
    let router = super::router_with_gate(state, Security::local(token, port), Arc::clone(&gate));
    runtime.spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let done = event_loop.create_proxy();
    let origin = format!("http://127.0.0.1:{port}");
    let report = report.clone();
    let output = output.to_path_buf();
    runtime.spawn(async move {
        let result =
            super::api::export_report(&folder, &gate, native.as_ref(), &origin, &report, output)
                .await;
        let _ = done.send_event(CliEvent::Done(result));
    });

    let mut outcome = None;
    event_loop.run_return(|event, target, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(CliEvent::Native(event)) => host.handle(target, event),
            Event::UserEvent(CliEvent::Done(result)) => {
                outcome = Some(result);
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
    drop(host);
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    outcome.unwrap_or_else(|| Err("the export ended before it finished".to_string()))
}
