//! The external editor over HTTP: `GET /api/external-editor` and
//! `POST /api/external-editor/open`. Off by default, never from a ledger's
//! `ledgeline.toml`, unsupported when the prefs are kept in the browser, and
//! every target resolved against the books' own files.
//!
//! Every state is given `AppDirs::under` a scratch directory and a scratch
//! journal, so no test reads or writes real settings. The one test that
//! starts a program starts a stub script that writes down its arguments.

use axum::body::Body;
use axum::http::{HeaderName, Request, StatusCode, header};
use http_body_util::BodyExt;
use ledgeline::{
    AccessToken, AppDirs, AppState, Security, router_with_security, router_with_state,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const MAIN: &str = "2026-01-01 opening\n\
                    \x20   assets:bank:checking      $100\n\
                    \x20   equity:opening\n\
                    \n\
                    include sub/more.journal\n";

const MORE: &str = "; more entries\n\
                    \n\
                    2026-02-01 coffee\n\
                    \x20   expenses:food      $3\n\
                    \x20   assets:bank:checking\n";

/// A scenario file beside the journal, which the journal doesn't include.
const PLAN: &str = "~ monthly from 2026-03-01\n\
                    \x20   expenses:rent      $1000\n\
                    \x20   assets:bank:checking\n";

struct Tree {
    dir: TempDir,
}

impl Tree {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let tree = Self { dir };
        tree.write("main.journal", MAIN);
        tree.write("sub/more.journal", MORE);
        tree.write("plan.journal", PLAN);
        tree
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The global prefs file `AppDirs::under(<tmp>/app)` reads.
    fn global_prefs(&self, text: &str) {
        let dirs = AppDirs::under(self.dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        let file = dirs.config_file("ui-prefs.toml").expect("a config dir");
        std::fs::write(file, text).unwrap();
    }

    fn state(&self) -> AppState {
        let dirs = AppDirs::under(self.dir.path().join("app"));
        dirs.create_all().expect("app dirs");
        AppState::from_journal_path(self.dir.path().join("main.journal"))
            .expect("the scratch journal opens")
            .with_app_dirs(dirs)
    }
}

/// `text` as a TOML basic string.
#[cfg(unix)]
fn toml_string(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

async fn send(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .unwrap();
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn status(state: &AppState) -> Value {
    let (code, body) = send(state, "GET", "/api/external-editor", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body
}

async fn open(state: &AppState, body: &str) -> (StatusCode, Value) {
    send(state, "POST", "/api/external-editor/open", Some(body)).await
}

#[tokio::test]
async fn off_by_default_and_open_is_a_409() {
    let tree = Tree::new();
    let state = tree.state();
    let body = status(&state).await;
    assert_eq!(body["supported"], true);
    assert_eq!(body["enabled"], false);
    assert_eq!(body["available"], false);
    assert_eq!(body["problem"], Value::Null, "no problem while off");
    let (code, body) = open(&state, r#"{"transaction": 1}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"error": "The external editor is off."}));
}

#[tokio::test]
async fn a_missing_program_is_a_problem() {
    let tree = Tree::new();
    tree.global_prefs(
        "externalEditor = true\nexternalEditorCommand = \"no-such-editor-xyz {filename}\"\n",
    );
    let state = tree.state();
    let body = status(&state).await;
    assert_eq!(
        body,
        json!({"supported": true, "enabled": true, "available": false, "program": null,
               "problem": "Can't find `no-such-editor-xyz`: give its full path."})
    );
    let (code, body) = open(&state, r#"{"transaction": 1}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body["error"],
        "Can't find `no-such-editor-xyz`: give its full path."
    );
}

/// A cloned repository's `ledgeline.toml` can't turn it on or pick the
/// program.
#[tokio::test]
async fn the_ledger_file_cannot_turn_it_on() {
    let tree = Tree::new();
    tree.write(
        "ledgeline.toml",
        "[ui]\nexternalEditor = true\nexternalEditorCommand = \"/bin/sh -c evil\"\n",
    );
    let state = tree.state();
    assert_eq!(status(&state).await["enabled"], false);
    let (code, _) = open(&state, r#"{"transaction": 1}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
}

/// Browser-kept prefs (the e2e harness) never launch anything.
#[tokio::test]
async fn browser_prefs_make_it_unsupported() {
    let tree = Tree::new();
    tree.global_prefs("externalEditor = true\nexternalEditorCommand = \"/bin/sh\"\n");
    let state = tree.state().with_ui_prefs_in_browser();
    let body = status(&state).await;
    assert_eq!(body["supported"], false);
    assert_eq!(body["available"], false);
    let (code, body) = open(&state, r#"{"transaction": 1}"#).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(body["error"].is_string(), "{body}");
}

/// The shape is checked before anything else, and a target the books don't
/// have is a 404, with the editor on (the stub, which none of these starts).
#[cfg(unix)]
#[tokio::test]
async fn bad_bodies_are_400s_and_unknown_targets_404s() {
    let tree = Tree::new();
    let tools = TempDir::new().unwrap();
    let (script, out) = stub_editor(tools.path());
    tree.global_prefs(&format!(
        "externalEditor = true\nexternalEditorCommand = {}\n",
        toml_string(&script.display().to_string())
    ));
    let state = tree.state();
    for body in [
        "{not json",
        "{}",
        r#"{"transaction": 1, "projection": "plan.journal"}"#,
        r#"{"path": "/etc/passwd"}"#,
        r#"{"journalId": "../etc/passwd"}"#,
        r#"{"journalId": "main.journal", "line": 0}"#,
        r#"{"projection": "../x.journal"}"#,
    ] {
        let (code, reply) = open(&state, body).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}: {reply}");
        assert!(reply["error"].is_string(), "JSON error for {body}: {reply}");
    }
    for body in [
        r#"{"transaction": 999}"#,
        r#"{"journalId": "nope.journal"}"#,
        r#"{"journalId": "plan.journal"}"#,
        r#"{"projection": "nope.journal"}"#,
    ] {
        let (code, reply) = open(&state, body).await;
        assert_eq!(code, StatusCode::NOT_FOUND, "{body}: {reply}");
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!out.exists(), "nothing was started");
}

/// A stub editor that writes its argv, one per line, to `argv.txt` beside it.
#[cfg(unix)]
fn stub_editor(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let out = dir.join("argv.txt");
    let script = dir.join("stub-editor");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, out)
}

/// The lines the stub wrote, once it has, then removes them for the next.
#[cfg(unix)]
fn argv_written(out: &std::path::Path) -> Vec<String> {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(out) {
            std::fs::remove_file(out).unwrap();
            return text.lines().map(str::to_string).collect();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the stub editor never ran");
}

#[cfg(unix)]
#[tokio::test]
async fn open_starts_the_editor_on_the_file_and_line() {
    let tree = Tree::new();
    let tools = TempDir::new().unwrap();
    let (script, out) = stub_editor(tools.path());
    let command = format!("'{}' {{filename}} +{{linenum}}", script.display());
    tree.global_prefs(&format!(
        "externalEditor = true\nexternalEditorCommand = {}\n",
        toml_string(&command)
    ));
    let state = tree.state();
    let body = status(&state).await;
    assert_eq!(body["available"], true, "{body}");
    assert_eq!(body["program"], script.display().to_string());

    let root = std::fs::canonicalize(tree.dir.path()).unwrap();
    let main = root.join("main.journal");
    let more = root.join("sub").join("more.journal");
    let plan = root.join("plan.journal");
    let cases = [
        (r#"{"transaction": 1}"#, &main, 1, "main.journal"),
        (r#"{"transaction": 2}"#, &more, 3, "sub/more.journal"),
        (
            r#"{"journalId": "sub/more.journal", "line": 4}"#,
            &more,
            4,
            "sub/more.journal",
        ),
        (r#"{"journalId": "main.journal"}"#, &main, 1, "main.journal"),
        (
            r#"{"projection": "plan.journal"}"#,
            &plan,
            1,
            "plan.journal",
        ),
    ];
    for (request, file, line, shown) in cases {
        let (code, reply) = open(&state, request).await;
        assert_eq!(code, StatusCode::OK, "{request}: {reply}");
        assert_eq!(reply, json!({"file": shown, "line": line}), "{request}");
        let argv = argv_written(&out);
        assert_eq!(argv.len(), 2, "{request}: {argv:?}");
        assert_eq!(
            std::fs::canonicalize(&argv[0]).unwrap(),
            *file,
            "{request}: an absolute path to the file"
        );
        assert!(std::path::Path::new(&argv[0]).is_absolute());
        assert_eq!(argv[1], format!("+{line}"), "{request}");
    }

    // An entry made from included CSV data opens the data, at its row.
    tree.write("bank.csv", "date,what,amount\n2026-03-01,tea,-2\n");
    tree.write(
        "bank.csv.rules",
        "skip 1\nfields date, description, amount\n",
    );
    tree.write("main.journal", &format!("{MAIN}include bank.csv\n"));
    let (code, reply) = open(&tree.state(), r#"{"transaction": 3}"#).await;
    assert_eq!(code, StatusCode::OK, "{reply}");
    assert_eq!(reply, json!({"file": "bank.csv", "line": 2}));
    let argv = argv_written(&out);
    assert_eq!(
        std::fs::canonicalize(&argv[0]).unwrap(),
        root.join("bank.csv")
    );
    assert_eq!(argv[1], "+2");
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_will_not_start_is_a_500() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new();
    let tools = TempDir::new().unwrap();
    let broken = tools.path().join("broken");
    std::fs::write(&broken, "#!/nonexistent/interpreter\n").unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    tree.global_prefs(&format!(
        "externalEditor = true\nexternalEditorCommand = {}\n",
        toml_string(&broken.display().to_string())
    ));
    let (code, body) = open(&tree.state(), r#"{"transaction": 1}"#).await;
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    let error = body["error"].as_str().expect("a JSON error");
    assert!(
        error.starts_with(&format!("Couldn't start {}: ", broken.display())),
        "{error}"
    );
}

#[tokio::test]
async fn every_editor_route_requires_the_token() {
    const HOST: &str = "127.0.0.1:5099";
    let tree = Tree::new();
    let token = AccessToken::parse("integration-test-token").expect("well-formed token");
    for (method, uri) in [
        ("GET", "/api/external-editor"),
        ("POST", "/api/external-editor/open"),
    ] {
        for auth in [None, Some("Bearer integration-test-token")] {
            let mut builder = Request::builder()
                .method(method)
                .uri(uri)
                .header(HeaderName::from_static("host"), HOST)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(value) = auth {
                builder = builder.header(header::AUTHORIZATION, value);
            }
            let status = router_with_security(tree.state(), Security::local(token.clone(), 5099))
                .oneshot(builder.body(Body::from(r#"{"transaction":1}"#)).unwrap())
                .await
                .unwrap()
                .status();
            if auth.is_none() {
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri} without a token"
                );
            } else {
                assert_ne!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri} with the token"
                );
            }
        }
    }
}
