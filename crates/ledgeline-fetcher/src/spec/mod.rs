//! OpenAPI 3.0/3.1 reader, scoped to what the fetcher needs: find an
//! operation, place parameters, and list the scalar fields of its response.
//!
//! The document is kept as one `serde_json::Value` and walked on demand
//! rather than mapped into a typed OpenAPI model: big specs (GitHub's is
//! ~15 MB) only ever need a few operations read. JSON only; YAML specs must
//! be converted first.

mod fields;
mod operation;

use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{Error, Result};

pub use fields::MAX_FIELD_DEPTH;
pub use operation::{BuiltRequest, Operation, ParamLocation, Parameter, build_url};

/// A parsed OpenAPI document.
#[derive(Debug, Clone)]
pub struct Spec {
    doc: Value,
    /// Where the document came from, when it was a URL; relative `servers`
    /// URLs resolve against it.
    origin: Option<Url>,
}

/// How [`load`] treats URL specs.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// Download again even when a cached copy exists.
    pub refresh: bool,
    /// Where downloaded specs are kept; `None` is
    /// `<OS cache dir>/ledgeline-fetcher/specs`.
    pub cache_dir: Option<PathBuf>,
}

/// Load a spec from an https URL (cached on disk) or a path relative to
/// `base_dir`.
pub async fn load(source: &str, base_dir: &Path, options: &LoadOptions) -> Result<Spec> {
    reject_yaml(source)?;
    match Url::parse(source) {
        Ok(url) if matches!(url.scheme(), "https" | "http") => load_url(url, options).await,
        _ => {
            let path = base_dir.join(source);
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| Error::Spec(format!("can't read spec {}: {e}", path.display())))?;
            parse_off_thread(bytes, None).await
        }
    }
}

impl Spec {
    /// Parse a JSON OpenAPI document. `origin` is the URL it came from, if
    /// any.
    pub fn from_slice(bytes: &[u8], origin: Option<Url>) -> Result<Spec> {
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(Error::Spec(
                "the spec isn't JSON; YAML specs aren't supported, convert it to JSON first".into(),
            ));
        }
        let doc: Value = serde_json::from_slice(bytes)?;
        Spec::from_value(doc, origin)
    }

    pub fn from_value(doc: Value, origin: Option<Url>) -> Result<Spec> {
        check_kind(&doc)?;
        Ok(Spec {
            doc: drop_examples(doc),
            origin,
        })
    }

    /// The `$ref` target (`#/components/...`) within this document.
    fn resolve_ref(&self, reference: &str) -> Option<&Value> {
        reference
            .strip_prefix('#')
            .and_then(|pointer| self.doc.pointer(pointer))
    }

    /// Follow `$ref` chains until a non-reference object; `None` for
    /// dangling, external or circular references.
    fn deref<'a>(&'a self, value: &'a Value) -> Option<&'a Value> {
        std::iter::successors(Some(value), |v| {
            v.get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| self.resolve_ref(r))
        })
        // Chains longer than this are cycles in practice.
        .take(32)
        .find(|v| v.get("$ref").is_none())
    }
}

fn check_kind(doc: &Value) -> Result<()> {
    let version = doc.get("openapi").and_then(Value::as_str);
    if doc.get("discoveryVersion").is_some() {
        Err(Error::Spec(
            "Discovery documents aren't supported yet".into(),
        ))
    } else if doc.get("swagger").is_some() {
        Err(Error::Spec(
            "Swagger 2.0 isn't supported; only OpenAPI 3.0 and 3.1".into(),
        ))
    } else if version.is_some_and(|v| v.starts_with("3.")) {
        Ok(())
    } else {
        Err(Error::Spec(format!(
            "not an OpenAPI 3.x document (openapi: {})",
            version.unwrap_or("missing")
        )))
    }
}

/// `components.examples` is a large share of big specs (1.5 of GitHub's
/// 8 MB) and never read; the `$ref`s to it just dangle.
fn drop_examples(doc: Value) -> Value {
    match doc {
        Value::Object(mut root) => {
            if let Some(Value::Object(components)) = root.get_mut("components") {
                components.remove("examples");
            }
            Value::Object(root)
        }
        other => other,
    }
}

fn reject_yaml(source: &str) -> Result<()> {
    let lower = source.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or(&lower);
    if path.ends_with(".yaml") || path.ends_with(".yml") {
        Err(Error::Spec(format!(
            "{source}: YAML specs aren't supported; convert it to JSON first (for example `yq -o json`)"
        )))
    } else {
        Ok(())
    }
}

async fn parse_off_thread(bytes: Vec<u8>, origin: Option<Url>) -> Result<Spec> {
    tokio::task::spawn_blocking(move || Spec::from_slice(&bytes, origin))
        .await
        .map_err(|e| Error::Spec(format!("parsing the spec failed: {e}")))?
}

async fn load_url(url: Url, options: &LoadOptions) -> Result<Spec> {
    // Plain http only for this machine (local mirrors and tests): a spec
    // decides where requests, and so credentials, are sent.
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !loopback {
        return Err(Error::Spec(format!("{url}: spec URLs must be https")));
    }
    let dir = match &options.cache_dir {
        Some(dir) => dir.clone(),
        None => default_cache_dir()?,
    };
    let file = dir.join(format!("{}.json", sha256_hex(url.as_str())));
    let cached = if options.refresh {
        None
    } else {
        tokio::fs::read(&file).await.ok()
    };
    match cached {
        Some(bytes) => parse_off_thread(bytes, Some(url)).await,
        None => {
            let bytes = download(&url).await?;
            // Parse before caching so an error page never sticks.
            let spec = parse_off_thread(bytes.clone(), Some(url)).await?;
            write_private_atomic(&dir, &file, &bytes).await?;
            Ok(spec)
        }
    }
}

fn default_cache_dir() -> Result<PathBuf> {
    dirs::cache_dir()
        .map(|d| d.join("ledgeline-fetcher").join("specs"))
        .ok_or_else(|| Error::Spec("no cache directory on this system".into()))
}

/// The cache file name for a spec URL.
pub fn cache_file_name(url: &str) -> String {
    format!("{}.json", sha256_hex(url))
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn download(url: &Url) -> Result<Vec<u8>> {
    let http = |e: reqwest::Error| Error::Http(format!("{url}: {e}"));
    let response = reqwest::Client::builder()
        .user_agent(concat!("ledgeline-fetcher/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(http)?
        .get(url.clone())
        .send()
        .await
        .map_err(http)?;
    let status = response.status();
    if !status.is_success() {
        return Err(Error::Http(format!("{url}: {status}")));
    }
    Ok(response.bytes().await.map_err(http)?.to_vec())
}

/// Write via a temporary file and rename, so a reader never sees half a
/// spec; user-only permissions since recipes may point at private specs.
async fn write_private_atomic(dir: &Path, file: &Path, bytes: &[u8]) -> Result<()> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir).await?;

    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("spec");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut open = tokio::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    open.mode(0o600);
    let written = async {
        use tokio::io::AsyncWriteExt;
        let mut out = open.open(&tmp).await?;
        out.write_all(bytes).await?;
        out.sync_all().await?;
        tokio::fs::rename(&tmp, file).await
    }
    .await;
    if written.is_err() {
        // Best effort: the error being reported matters more.
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    Ok(written?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_other_document_kinds() {
        let err = |doc: Value| Spec::from_value(doc, None).unwrap_err().to_string();
        assert!(err(json!({"discoveryVersion": "v1"})).contains("Discovery"));
        assert!(err(json!({"swagger": "2.0"})).contains("Swagger"));
        assert!(err(json!({"info": {}})).contains("missing"));
        assert!(Spec::from_value(json!({"openapi": "3.1.0"}), None).is_ok());
    }

    #[test]
    fn rejects_yaml() {
        assert!(reject_yaml("api.yaml").is_err());
        assert!(reject_yaml("https://x/api.YML?raw=1").is_err());
        assert!(reject_yaml("api.json").is_ok());
        let err = Spec::from_slice(b"openapi: 3.0.0\n", None).unwrap_err();
        assert!(err.to_string().contains("YAML"));
    }

    #[test]
    fn drops_component_examples_only() {
        let spec = Spec::from_value(
            json!({"openapi": "3.0.0", "components": {"examples": {"a": 1}, "schemas": {"s": {}}}}),
            None,
        )
        .unwrap();
        assert_eq!(spec.doc["components"], json!({"schemas": {"s": {}}}));
    }

    #[test]
    fn deref_follows_chains_and_stops_on_cycles() {
        let spec = Spec::from_value(
            json!({"openapi": "3.0.0", "components": {"schemas": {
                "a": {"$ref": "#/components/schemas/b"},
                "b": {"type": "string"},
                "c": {"$ref": "#/components/schemas/c"}
            }}}),
            None,
        )
        .unwrap();
        let r = |s: &str| json!({"$ref": s});
        assert_eq!(
            spec.deref(&r("#/components/schemas/a")),
            Some(&json!({"type": "string"}))
        );
        assert_eq!(spec.deref(&r("#/components/schemas/c")), None);
        assert_eq!(spec.deref(&r("#/components/schemas/zz")), None);
        assert_eq!(spec.deref(&r("other.json#/x")), None);
    }

    #[test]
    fn cache_name_is_sha256_of_url() {
        assert_eq!(
            cache_file_name("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.json"
        );
    }
}
