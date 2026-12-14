//! The detail cache: per-record detail responses kept on disk so a re-run
//! doesn't spend thousands of requests on things that never change.
//!
//! It lives in the OS per-user cache folder, never next to the rules file:
//! that folder is often a git repo or synced, and these are full API
//! responses. Layout: `<root>/<profile or "anonymous">/<host>/<sha256>.json`,
//! so removing a profile can remove its folder. Folders are 0700 and files
//! 0600 on unix. Deleting any of it is always safe.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{CacheSettings, ProfileName, Ttl};
use crate::error::Result;
use crate::http::PreparedRequest;

/// The folder name under the OS cache folder.
pub const DIR_NAME: &str = "ledgeline-fetcher";

const ANONYMOUS: &str = "anonymous";

/// Where an entry lives: `<profile>/<host>/<hash>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    profile: String,
    host: String,
    hash: String,
}

impl CacheKey {
    /// The key for a request: sha256 of `METHOD\nURL\nBODY`, with the URL's
    /// query sorted so parameter order doesn't split the cache. Credentials
    /// play no part; the profile folder keeps accounts apart.
    #[must_use]
    pub fn for_request(req: &PreparedRequest, profile: Option<&ProfileName>) -> Self {
        let url = sorted_query_url(req);
        let mut hasher = Sha256::new();
        hasher.update(req.method.as_str().as_bytes());
        hasher.update(b"\n");
        hasher.update(url.as_bytes());
        hasher.update(b"\n");
        hasher.update(req.body.as_deref().unwrap_or_default());
        Self {
            profile: profile.map_or_else(|| ANONYMOUS.to_string(), |p| safe_segment(&p.0)),
            host: safe_segment(&req.host().unwrap_or_default()),
            hash: hex(&hasher.finalize()),
        }
    }

    /// The path relative to the cache root.
    #[must_use]
    pub fn relative_path(&self) -> PathBuf {
        [
            self.profile.as_str(),
            self.host.as_str(),
            &format!("{}.json", self.hash),
        ]
        .iter()
        .collect()
    }
}

fn sorted_query_url(req: &PreparedRequest) -> String {
    let full = req.full_url();
    let mut pairs: Vec<(String, String)> = full
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    pairs.sort();
    let mut url = full;
    url.set_query(None);
    url.set_fragment(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs.iter());
    }
    url.to_string()
}

/// A folder name that can't escape its parent or upset Windows (`:` in
/// `host:port`).
fn safe_segment(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One cached response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// When it was fetched (or last confirmed by a 304), unix seconds.
    pub fetched_at: i64,
    pub etag: Option<String>,
    pub status: u16,
    pub body: Value,
}

impl Entry {
    #[must_use]
    pub fn new(fetched_at: DateTime<Utc>, etag: Option<String>, status: u16, body: Value) -> Self {
        Self {
            fetched_at: fetched_at.timestamp(),
            etag,
            status,
            body,
        }
    }

    /// The same entry, confirmed fresh at `now` (after a 304).
    #[must_use]
    pub fn refreshed(self, now: DateTime<Utc>) -> Self {
        Self {
            fetched_at: now.timestamp(),
            ..self
        }
    }
}

/// What a lookup found.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// Within its TTL: use it.
    Fresh(Entry),
    /// Expired, but it has an ETag: send `If-None-Match` with it, and on a
    /// 304 use this entry (and [`Cache::put`] it [`Entry::refreshed`]).
    Revalidate(Entry),
    /// Nothing usable.
    Miss,
}

/// The cache, rooted at one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// The cache the settings ask for: `None` when disabled, or when there's
    /// no `--cache-dir` and the OS has no cache folder.
    #[must_use]
    pub fn from_settings(settings: &CacheSettings) -> Option<Self> {
        if settings.disabled {
            return None;
        }
        settings
            .dir
            .clone()
            .or_else(|| dirs::cache_dir().map(|d| d.join(DIR_NAME)))
            .map(Self::at)
    }

    /// A cache rooted at `root` exactly (created on first write).
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Look up `key` as of now.
    pub async fn get(&self, key: &CacheKey, ttl: Ttl) -> Lookup {
        self.get_at(key, ttl, Utc::now()).await
    }

    /// Look up `key` as of `now`. A missing, unreadable or corrupt entry is
    /// a miss: the cache is only ever an optimisation.
    pub async fn get_at(&self, key: &CacheKey, ttl: Ttl, now: DateTime<Utc>) -> Lookup {
        let Ok(bytes) = tokio::fs::read(self.root.join(key.relative_path())).await else {
            return Lookup::Miss;
        };
        let Ok(entry) = serde_json::from_slice::<Entry>(&bytes) else {
            return Lookup::Miss;
        };
        let fresh = match ttl {
            Ttl::Forever => true,
            Ttl::Seconds(secs) => {
                let age = now.timestamp().saturating_sub(entry.fetched_at);
                // An entry from the future (clock moved back) counts as
                // fresh rather than looping on refetches.
                u64::try_from(age).map_or(true, |age| age < secs)
            }
        };
        match (fresh, entry.etag.is_some()) {
            (true, _) => Lookup::Fresh(entry),
            (false, true) => Lookup::Revalidate(entry),
            (false, false) => Lookup::Miss,
        }
    }

    /// Store `entry` under `key`, atomically: written to a temporary file in
    /// the same folder, then renamed over the old one, so a reader never
    /// sees half an entry.
    ///
    /// # Errors
    /// [`crate::Error::Io`] when the folder or file can't be written.
    pub async fn put(&self, key: &CacheKey, entry: &Entry) -> Result<()> {
        let path = self.root.join(key.relative_path());
        let dir = path
            .parent()
            .map_or_else(|| self.root.clone(), Path::to_path_buf);
        create_private_dir(&dir).await?;
        let bytes = serde_json::to_vec(entry)?;
        let tmp = TempFile::new(dir.join(format!(".{}.{}", key.hash, temp_suffix())));
        write_private(tmp.path(), &bytes).await?;
        tokio::fs::rename(tmp.path(), &path).await?;
        tmp.keep();
        Ok(())
    }

    /// Remove everything cached for a profile (`auth remove`).
    ///
    /// # Errors
    /// [`crate::Error::Io`] when it exists but can't be removed.
    pub async fn remove_profile(&self, profile: &ProfileName) -> Result<()> {
        match tokio::fs::remove_dir_all(self.root.join(safe_segment(&profile.0))).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Unique enough for temp names within one folder: pid, time, counter.
/// A temporary file that is deleted when dropped, unless [`TempFile::keep`]
/// says it was renamed into place. A run dropped mid-write (a cancelled
/// import) leaves neither a half-written entry nor a stray temp file.
pub(crate) struct TempFile(Option<PathBuf>);

impl TempFile {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    pub(crate) fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    /// It has been renamed away: nothing to delete.
    pub(crate) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            // Best effort, and quick: a missing file is fine.
            let _ = std::fs::remove_file(path);
        }
    }
}

fn temp_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}.{}.{}.tmp",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

async fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir).await
}

async fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    file.write_all(bytes).await?;
    file.flush().await?;
    file.sync_all().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn req(url: &str) -> PreparedRequest {
        PreparedRequest::get(Url::parse(url).expect("url"))
    }

    #[test]
    fn query_order_does_not_matter() {
        let a = CacheKey::for_request(&req("https://h.test/x?b=2&a=1"), None);
        let b = CacheKey::for_request(&req("https://h.test/x?a=1").with_query("b", "2"), None);
        assert_eq!(a, b);
        let c = CacheKey::for_request(&req("https://h.test/x?a=1&b=3"), None);
        assert_ne!(a, c);
    }

    #[test]
    fn paths_are_safe() {
        let key = CacheKey::for_request(
            &req("http://127.0.0.1:8080/x"),
            Some(&ProfileName("..".into())),
        );
        let path = key.relative_path();
        let parts: Vec<_> = path
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        assert_eq!(parts[0], "_..");
        assert_eq!(parts[1], "127.0.0.1_8080");
        assert!(parts[2].ends_with(".json") && parts[2].len() == 64 + 5);
    }
}
