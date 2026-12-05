//! Files a cloud provider lists but has not downloaded (plan 51 V11), over
//! the sample books: which keep the books from opening, which they open
//! without (and say so), and how they fill in once downloaded.
//!
//! Nothing but a file provider can make a file dataless (`SF_DATALESS` is a
//! system flag), so the tests stand one in: a file whose modification time
//! is [`EVICTED_SECS`] is "not downloaded", to both the books' vault
//! ([`EvictableVault`], refusing its reads as `CoordinatedVault` does) and
//! MBR's (the same probe, as `mbr_probe` is on Apple). "Downloading" it is
//! giving it any other time, which is also what a provider's download does
//! to the stamp the refresh compares.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures::executor::block_on;
use ledgeline_core::vault::{
    Availability, Entry, LocalVault, Revision, Vault, VaultError, VaultPath,
};
use serde_json::{Value, json};

use super::*;

/// "Not downloaded": a modification time of 2001-09-09, which no file the
/// sample writes has.
const EVICTED_SECS: u64 = 1_000_000_007;

fn evicted_time() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(EVICTED_SECS)
}

const TODAY: &str = "2026-11-29";

fn is_evicted(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file() && metadata.modified().ok() == Some(evicted_time())
}

fn books_probe(metadata: &std::fs::Metadata) -> Availability {
    if is_evicted(metadata) {
        Availability::NotDownloaded
    } else {
        Availability::Local
    }
}

fn mbr_test_probe(metadata: &std::fs::Metadata) -> MbrAvailability {
    if is_evicted(metadata) {
        MbrAvailability::NotDownloaded
    } else {
        MbrAvailability::Local
    }
}

/// The books' vault over a folder whose evicted files are not downloaded:
/// listed with their names, refused on read before any byte is read, as
/// `CoordinatedVault` refuses a dataless file. Download requests are
/// recorded, not acted on: the test decides when a file "arrives".
#[derive(Debug)]
struct EvictableVault {
    local: LocalVault,
    requested: Mutex<Vec<String>>,
}

impl EvictableVault {
    fn new(root: &Path) -> Self {
        Self {
            local: LocalVault::new(root).with_availability_probe(books_probe),
            requested: Mutex::default(),
        }
    }

    fn requested(&self) -> Vec<String> {
        let mut requested = self.requested.lock().unwrap().clone();
        requested.sort();
        requested.dedup();
        requested
    }

    fn require_local(&self, path: &VaultPath) -> Result<(), VaultError> {
        if self.local.availability(path) == Availability::NotDownloaded {
            return Err(VaultError::NotDownloaded {
                path: path.to_string(),
            });
        }
        Ok(())
    }
}

impl Vault for EvictableVault {
    fn root(&self) -> &Path {
        self.local.root()
    }

    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.local.stat(path)
    }

    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.local.list_dir(dir, cap)
    }

    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.local.canonicalize(path)
    }

    fn read(&self, path: &VaultPath) -> Result<Vec<u8>, VaultError> {
        self.require_local(path)?;
        self.local.read(path)
    }

    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.require_local(path)?;
        self.local.read_prefix(path, max_len)
    }

    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.require_local(path)?;
        self.local.read_pinned(path, cap)
    }

    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        self.require_local(path)?;
        self.local.replace(path, bytes, expected)
    }

    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.local.write_atomic(path, bytes)
    }

    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.local.create_new(path, bytes)
    }

    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.local.create_dir_all(path)
    }

    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.local.remove_file(path)
    }

    fn availability(&self, path: &VaultPath) -> Availability {
        self.local.availability(path)
    }

    fn request_download(&self, paths: &[VaultPath]) {
        self.requested
            .lock()
            .unwrap()
            .extend(paths.iter().map(ToString::to_string));
    }

    fn local_path(&self, path: &VaultPath) -> Option<PathBuf> {
        self.local.local_path(path)
    }
}

/// The sample books in a temp folder.
struct Sample {
    _dir: tempfile::TempDir,
    folder: PathBuf,
}

impl Sample {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Sample");
        let main = write_sample_books(folder.to_string_lossy().into_owned(), TODAY.to_string())
            .expect("writes");
        assert_eq!(main, "books.journal");
        Self {
            folder: folder.canonicalize().unwrap(),
            _dir: dir,
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.folder.join(relative)
    }

    /// The first file under `dir` (relative) whose name satisfies `pick`.
    fn find(&self, dir: &str, pick: impl Fn(&str) -> bool) -> String {
        let mut names: Vec<String> = std::fs::read_dir(self.path(dir))
            .unwrap_or_else(|e| panic!("{dir}: {e}"))
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| pick(name))
            .collect();
        names.sort();
        let name = names
            .first()
            .unwrap_or_else(|| panic!("nothing picked in {dir}"));
        format!("{dir}/{name}")
    }

    /// The file whose text contains `needle`, anywhere in the folder.
    fn containing(&self, needle: &str) -> String {
        fn walk(root: &Path, dir: &Path, needle: &str) -> Option<String> {
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .ok()?
                .map(|e| e.unwrap().path())
                .collect();
            entries.sort();
            entries.into_iter().find_map(|path| {
                if path.is_dir() {
                    walk(root, &path, needle)
                } else {
                    std::fs::read_to_string(&path)
                        .ok()
                        .filter(|text| text.contains(needle))
                        .map(|_| {
                            path.strip_prefix(root)
                                .unwrap()
                                .to_string_lossy()
                                .into_owned()
                        })
                }
            })
        }
        walk(&self.folder, &self.folder, needle).unwrap_or_else(|| panic!("no file holds {needle}"))
    }

    fn set_time(&self, relative: &str, time: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(self.path(relative))
            .unwrap_or_else(|e| panic!("{relative}: {e}"))
            .set_modified(time)
            .unwrap();
    }

    fn evict(&self, relative: &str) {
        self.set_time(relative, evicted_time());
    }

    fn download(&self, relative: &str) {
        self.set_time(relative, SystemTime::now());
    }

    fn open(&self, vault: &Arc<EvictableVault>) -> Result<Arc<InvoicerApp>, MobileError> {
        InvoicerApp::with_vault_probed(
            Arc::clone(vault) as Arc<dyn Vault>,
            None,
            VaultPath::new("books.journal").unwrap(),
            ledgeline_ffi::mobile::mobile_dirs(None, None),
            None,
            Some(mbr_test_probe as MbrProbe),
        )
    }
}

struct Reply {
    status: u16,
    headers: Vec<Header>,
    body: Vec<u8>,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text()))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }
}

fn send(app: &InvoicerApp, method: &str, path: &str, accept: &str, body: Option<&Value>) -> Reply {
    let mut headers = vec![
        Header::new("Accept", accept),
        Header::new("Authorization", &format!("Bearer {}", app.access_token())),
    ];
    let bytes = body.map_or_else(Vec::new, |b| {
        headers.push(Header::new("Content-Type", "application/json"));
        serde_json::to_vec(b).unwrap()
    });
    block_on(async {
        let response = app
            .handle(
                method.to_string(),
                format!("{ORIGIN}{path}"),
                headers,
                bytes,
            )
            .await
            .unwrap();
        Reply {
            status: response.status(),
            headers: response.headers(),
            body: response.read_all().await.unwrap(),
        }
    })
}

fn api(app: &InvoicerApp, path: &str) -> Value {
    let reply = send(app, "GET", path, "application/json", None);
    assert_eq!(reply.status, 200, "{path}: {}", reply.text());
    reply.json()
}

fn page(app: &InvoicerApp, path: &str) -> Reply {
    send(app, "GET", path, "text/html,application/xhtml+xml", None)
}

/// MBR's URL of an invoice note (`invoices/<stem>.md` → `/invoices/<stem>/`).
fn page_of(note: &str) -> String {
    let stem = note.trim_end_matches(".md").replace(' ', "%20");
    format!("/{stem}/")
}

fn sorted(mut paths: Vec<String>) -> Vec<String> {
    paths.sort();
    paths
}

/// What the books show of themselves: the sidebar's counts.
fn counts(app: &InvoicerApp) -> (Value, Value, Value, Value, Value) {
    let books = api(app, "/api/books");
    (
        books["customers"].clone(),
        books["invoices"]["all"].clone(),
        books["catalog"].clone(),
        books["templates"].clone(),
        books["downloading"].clone(),
    )
}

/// A customer note, an invoice note, the template every invoice uses, the
/// catalog, the company note and a time file, each not downloaded: the
/// books open without them, ask for every one, say which are coming, hold
/// back what they could get wrong (a new number, a Send), and read each in
/// once the refresh finds it downloaded.
#[test]
fn evicted_notes_open_without_them_and_fill_in_once_downloaded() {
    let sample = Sample::new();
    let customer = sample.find("customers", |n| n.starts_with("Bluebird"));
    let invoice = sample.find("invoices", |n| n.ends_with("Invoice 1007.md"));
    let template = sample.find("invoices/tpl", |n| {
        n.ends_with(".html") && !n.starts_with('_')
    });
    let catalog = sample.containing("type: catalog");
    let company = "company/Juniper Studio.md".to_string();
    let time = sample.find("time", |n| {
        n.ends_with(".timedot") || n.ends_with(".timeclock")
    });
    let evicted = sorted(vec![
        customer.clone(),
        invoice.clone(),
        template.clone(),
        catalog.clone(),
        company.clone(),
        time.clone(),
    ]);

    // As it is with everything downloaded.
    let full = {
        let vault = Arc::new(EvictableVault::new(&sample.folder));
        let app = sample.open(&vault).expect("opens");
        assert!(app.not_downloaded().is_empty());
        assert!(vault.requested().is_empty(), "nothing to ask for");
        counts(&app)
    };
    assert_eq!(full.4, json!([]), "nothing downloading: {full:?}");
    assert_eq!(
        api(
            &sample
                .open(&Arc::new(EvictableVault::new(&sample.folder)))
                .unwrap(),
            "/api/books"
        )["downloadingFrom"],
        Value::Null,
        "a temp folder is no cloud"
    );
    let unbilled_full = {
        let vault = Arc::new(EvictableVault::new(&sample.folder));
        let app = sample.open(&vault).expect("opens");
        api(&app, &format!("/api/time/unbilled?today={TODAY}"))
    };

    for path in &evicted {
        sample.evict(path);
    }
    let vault = Arc::new(EvictableVault::new(&sample.folder));
    let app = sample
        .open(&vault)
        .expect("a missing note does not keep the books shut");

    // Every one asked for, and named.
    assert_eq!(sorted(app.not_downloaded()), evicted);
    for path in &evicted {
        assert!(
            vault.requested().contains(path),
            "{path} not requested: {:?}",
            vault.requested()
        );
    }
    let (customers, invoices, catalog_items, templates, downloading) = counts(&app);
    assert_eq!(
        sorted(serde_json::from_value(downloading).unwrap()),
        evicted
    );
    assert_eq!(
        customers,
        json!(full.0.as_u64().unwrap() - 1),
        "the customer waits"
    );
    assert_eq!(
        invoices,
        json!(full.1.as_u64().unwrap() - 1),
        "the invoice waits"
    );
    assert_eq!(catalog_items, json!(0), "the catalog waits");
    let _ = templates;

    // A new invoice could take the evicted draft's number; a Send could go
    // out without the company. Both wait, saying why.
    let create = send(
        &app,
        "POST",
        "/api/invoices",
        "application/json",
        Some(&json!({"customer": "[[Maya Patel]]", "date": TODAY})),
    );
    assert_eq!(create.status, 503, "{}", create.text());
    assert_eq!(create.json()["code"], "downloading");
    let send_it = send(
        &app,
        "POST",
        "/api/invoices/1008/send",
        "application/json",
        Some(&json!({})),
    );
    assert_eq!(send_it.status, 503, "{}", send_it.text());

    // MBR's page of the evicted invoice: "Downloading", retrying itself.
    let waiting = page(&app, &page_of(&invoice));
    assert_eq!(waiting.status, 503, "{}", waiting.text());
    assert!(waiting.header("refresh").is_some(), "retries itself");
    assert!(waiting.text().contains("Downloading"), "{}", waiting.text());

    // The time book waits too, rather than "does not parse".
    let unbilled = send(
        &app,
        "GET",
        &format!("/api/time/unbilled?today={TODAY}"),
        "application/json",
        None,
    );
    assert_eq!(unbilled.status, 503, "{}", unbilled.text());
    assert_eq!(unbilled.json()["downloading"], json!([time]));

    // Still downloading: the refresh says so, and asks again.
    let summary = block_on(app.refresh()).unwrap();
    assert_eq!(summary.outcome, RefreshOutcome::Pending, "{summary:?}");
    assert_eq!(sorted(summary.not_downloaded.clone()), evicted);

    // Downloaded: the next refresh reads them in.
    for path in &evicted {
        sample.download(path);
    }
    let summary = block_on(app.refresh()).unwrap();
    assert_eq!(summary.outcome, RefreshOutcome::Reloaded, "{summary:?}");
    assert!(summary.not_downloaded.is_empty(), "{summary:?}");
    assert!(app.not_downloaded().is_empty());
    assert_eq!(counts(&app), full, "everything is back");
    assert_eq!(
        api(&app, &format!("/api/time/unbilled?today={TODAY}")),
        unbilled_full
    );
    let arrived = page(&app, &page_of(&invoice));
    assert_eq!(arrived.status, 200, "{}", arrived.text());
    let create = send(
        &app,
        "POST",
        "/api/invoices",
        "application/json",
        Some(&json!({"customer": "[[Maya Patel]]", "date": TODAY})),
    );
    assert_eq!(create.status, 200, "{}", create.text());
}

/// An invoice whose template is not downloaded: MBR asks for it through
/// the books' vault (so the app's coordinator downloads it) and answers its
/// "Downloading" page, not an error; once it is here the page renders.
#[test]
fn an_invoice_page_waits_for_its_template_and_asks_for_it() {
    let sample = Sample::new();
    let template = sample.find("invoices/tpl", |n| {
        n.ends_with(".html") && !n.starts_with('_')
    });
    let invoice = sample.find("invoices", |n| n.ends_with("Invoice 1006.md"));
    let vault = Arc::new(EvictableVault::new(&sample.folder));
    let app = sample.open(&vault).expect("opens");
    sample.evict(&template);
    let asked_before = vault.requested();
    assert!(!asked_before.contains(&template));

    let waiting = page(&app, &page_of(&invoice));
    assert_eq!(waiting.status, 503, "{}", waiting.text());
    assert!(waiting.header("refresh").is_some());
    assert!(
        vault.requested().contains(&template),
        "MBR's request reaches the books' vault: {:?}",
        vault.requested()
    );

    sample.download(&template);
    let page = page(&app, &page_of(&invoice));
    assert_eq!(page.status, 200, "{}", page.text());
}

/// The journal and `ledgeline.toml` keep the books shut until they are
/// here, as in Ledgeline's app: the open is `NotDownloaded`, naming them,
/// their downloads requested; the app opens again once they land.
#[test]
fn the_journal_and_the_settings_keep_the_books_shut_until_downloaded() {
    for file in ["books.journal", "ledgeline.toml"] {
        let sample = Sample::new();
        sample.evict(file);
        let vault = Arc::new(EvictableVault::new(&sample.folder));
        match sample.open(&vault) {
            Err(MobileError::NotDownloaded { paths }) => assert_eq!(paths, vec![file.to_string()]),
            Err(other) => panic!("{file}: {other:?}"),
            Ok(_) => panic!("{file}: opened"),
        }
        assert!(
            vault.requested().contains(&file.to_string()),
            "{file}: {:?}",
            vault.requested()
        );
        sample.download(file);
        let app = sample.open(&vault).expect("opens once downloaded");
        assert_eq!(api(&app, "/api/books")["customers"], 4);
    }
}
