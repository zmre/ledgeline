//! The server over a vault with no local path: `AppState::from_vault` on a
//! `MemVault`, the read and edit routes through it, and `refresh()` — the
//! change check a host with no file watcher calls.

mod common;

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ledgeline::{AppState, Refreshed, router_with_state};
use ledgeline_core::vault::{
    Availability, Entry, MemVault, Revision, Vault, VaultError, VaultPath,
};
use serde_json::{Value, json};
use tower::ServiceExt;

const MAIN: &str = "include 2026.journal\n";
const TXNS: &str = "2026-01-02 coffee\n    expenses:food  $3.00\n    assets:cash\n";
const MORE: &str = "\n2026-01-03 lunch\n    expenses:food  $12.00\n    assets:cash\n";

fn vp(path: &str) -> VaultPath {
    VaultPath::new(path).expect("valid vault path")
}

fn books() -> Arc<MemVault> {
    Arc::new(
        MemVault::new()
            .with_file("books/main.journal", MAIN)
            .with_file("books/2026.journal", TXNS),
    )
}

fn state_over(vault: &Arc<MemVault>) -> AppState {
    let shared: Arc<dyn Vault> = Arc::clone(vault) as Arc<dyn Vault>;
    AppState::from_vault(shared, vp("books/main.journal")).expect("opens")
}

async fn request(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let uri = common::as_read(state, method, uri).await;
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "https://spa.example");
    let request = match body {
        Some(json) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&json).expect("serialize")))
            .expect("request builds"),
        None => builder.body(Body::empty()).expect("request builds"),
    };
    let response = router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("router responds");
    let status = response.status();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body collects")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn transaction_count(state: &AppState) -> usize {
    let (status, body) = request(state, "GET", "/transactions", None).await;
    assert_eq!(status, StatusCode::OK);
    body.as_array().expect("transactions array").len()
}

#[tokio::test]
async fn a_state_over_a_mem_vault_serves_the_journal_with_no_local_path() {
    let vault = books();
    let state = state_over(&vault);
    assert_eq!(transaction_count(&state).await, 1);
    let location = state.location().expect("bound to storage");
    assert_eq!(location.main(), &vp("books/main.journal"));
    assert_eq!(location.vault().local_path(location.main()), None);
    assert_eq!(
        state.source_files(),
        vec![
            vault.key(&vp("books/main.journal")),
            vault.key(&vp("books/2026.journal"))
        ]
    );
}

#[tokio::test]
async fn an_edit_writes_through_the_vault() {
    let vault = books();
    let state = state_over(&vault);
    let (status, body) = request(&state, "DELETE", "/api/transactions/1", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(transaction_count(&state).await, 0);
    assert!(!vault.text("books/2026.journal").unwrap().contains("coffee"));
    // Our own write is not something to refresh from.
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);
}

#[tokio::test]
async fn refresh_reloads_only_when_a_source_changed() {
    let vault = books();
    let state = state_over(&vault);
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);

    // An identical rewrite is not a change.
    vault.modify_externally("books/2026.journal", TXNS);
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);

    vault.modify_in_place("books/2026.journal", format!("{TXNS}{MORE}"));
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Reloaded);
    assert_eq!(transaction_count(&state).await, 2);
    assert_eq!(state.refresh().expect("refreshes"), Refreshed::Unchanged);
}

#[tokio::test]
async fn an_external_change_before_an_edit_is_a_conflict_not_a_clobber() {
    let vault = books();
    let state = state_over(&vault);
    let external = format!("{TXNS}{MORE}");
    vault.modify_in_place("books/2026.journal", &external);
    let (status, _) = request(
        &state,
        "PATCH",
        "/api/transactions/1",
        Some(json!({"description": "espresso"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(vault.text("books/2026.journal").unwrap(), external);
}

#[tokio::test]
async fn a_journal_still_in_the_cloud_cannot_be_opened_until_downloaded() {
    let vault = books();
    vault.set_availability("books/2026.journal", Availability::NotDownloaded);
    let shared: Arc<dyn Vault> = Arc::clone(&vault) as Arc<dyn Vault>;
    let error = AppState::from_vault(Arc::clone(&shared), vp("books/main.journal"))
        .err()
        .expect("not downloaded");
    assert!(error.to_string().contains("not downloaded"), "{error}");
    vault.request_download(&[vp("books/2026.journal")]);
    AppState::from_vault(shared, vp("books/main.journal")).expect("opens once local");
}

/// The books of a sync app that replaces `2026.journal` with a half-written
/// copy right after Ledgeline writes the main file.
#[derive(Debug)]
struct Syncing(MemVault);

impl Vault for Syncing {
    fn root(&self) -> &Path {
        self.0.root()
    }
    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.0.stat(path)
    }
    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.0.list_dir(dir, cap)
    }
    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.0.canonicalize(path)
    }
    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.0.read_prefix(path, max_len)
    }
    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.0.read_pinned(path, cap)
    }
    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        let written = self.0.replace(path, bytes, expected)?;
        self.0
            .write_atomic(&vp("books/2026.journal"), b"2026-01-02 cof\n    exp  $3x\n")?;
        Ok(written)
    }
    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.0.write_atomic(path, bytes)
    }
    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.0.create_new(path, bytes)
    }
    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.0.create_dir_all(path)
    }
    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.0.remove_file(path)
    }
}

/// A rule saved just before the journal stops reading is answered as saved,
/// not as it was.
#[tokio::test]
async fn a_saved_rule_is_shown_as_saved_when_the_journal_then_fails_to_reload() {
    let rule = "= expenses:food\n    (budget:food)  *-1\n";
    let vault: Arc<dyn Vault> = Arc::new(Syncing(
        MemVault::new()
            .with_file("books/main.journal", format!("{MAIN}\n{rule}"))
            .with_file("books/2026.journal", TXNS),
    ));
    let state = AppState::from_vault(Arc::clone(&vault), vp("books/main.journal")).expect("opens");
    let (_, listed) = request(&state, "GET", "/api/auto-rules", None).await;
    let (status, saved) = request(
        &state,
        "PUT",
        "/api/auto-rules",
        Some(json!({
            "journalId": "main.journal",
            "revision": listed["rules"][0]["revision"],
            "change": {"kind": "replace", "block": 0, "was": rule,
                       "rule": {"raw": rule.replace("*-1", "*-2")}},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let written = vault
        .read_to_string(&vp("books/main.journal"))
        .expect("reads");
    assert!(written.contains("*-2"), "{written}");
    assert_eq!(
        saved["rules"][0]["raw"],
        rule.replace("*-1", "*-2"),
        "{saved}"
    );
    assert_ne!(
        saved["rules"][0]["revision"], listed["rules"][0]["revision"],
        "the revision is the file's own now"
    );
    // The books shown are the last ones that read, and say so.
    let (_, info) = request(&state, "GET", "/api/journal", None).await;
    assert_ne!(info["reloadError"], Value::Null, "{info}");
}
