//! `apple-email-import.toml` in Ledgeline's config directory ([`default_path`]): the IMAP accounts.
//! Passwords are never in it (see [`crate::secrets`]).
//!
//! ```toml
//! [accounts.proton]
//! host = "127.0.0.1"
//! port = 1143
//! security = "starttls"           # starttls | tls
//! username = "me@proton.me"
//! mailbox = "All Mail"
//! tls_cert = "~/.config/protonmail/bridge/cert.pem"
//! currency = "CAD"                # what `$` and `¥` mean; default USD and JPY
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ledgeline_shell::AppDirs;
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::receipt::Currency;

/// The file name under the config directory.
pub const FILE: &str = "apple-email-import.toml";

/// How the connection is encrypted. There is deliberately no plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte (port 993).
    Tls,
    /// Plain greeting, then `STARTTLS` before anything else (Proton Bridge).
    Starttls,
}

impl Security {
    #[must_use]
    pub fn default_port(self) -> u16 {
        match self {
            Security::Tls => 993,
            Security::Starttls => 143,
        }
    }
}

/// One `[accounts.NAME]` table, as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccount {
    host: String,
    port: Option<u16>,
    security: Option<Security>,
    username: String,
    mailbox: Option<String>,
    tls_cert: Option<String>,
    currency: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    accounts: BTreeMap<String, RawAccount>,
}

/// One IMAP account, defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The `[accounts.NAME]` key, which is also the keychain account.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    /// Default `All Mail`: people file receipts away.
    pub mailbox: String,
    /// A PEM certificate the server must present exactly (Proton Bridge's
    /// self-signed one). `None`: the usual public CA roots.
    pub tls_cert: Option<PathBuf>,
    /// The storefront's currency: what the receipts' `$` and `¥` mean
    /// (see [`crate::receipt::Symbols`]). `None`: USD and JPY.
    pub currency: Option<Currency>,
}

/// The parsed config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub path: PathBuf,
    pub accounts: BTreeMap<String, Account>,
}

impl Config {
    /// The account called `name`.
    ///
    /// # Errors
    /// [`Error::UnknownAccount`].
    pub fn account(&self, name: &str) -> Result<&Account> {
        self.accounts
            .get(name)
            .ok_or_else(|| Error::UnknownAccount {
                name: name.to_string(),
                path: self.path.clone(),
            })
    }
}

/// The file in the config directory every Ledgeline app shares
/// ([`AppDirs::from_env`]): `$LEDGELINE_CONFIG_DIR` when set, else
/// `~/Library/Application Support/ledgeline` on macOS, `~/.config/ledgeline`
/// on Linux, `%APPDATA%\ledgeline` on Windows (or the portable `data\config`).
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    AppDirs::from_env().config_dir.map(|dir| dir.join(FILE))
}

/// `~/x` → `$HOME/x`. Anything else unchanged.
fn expand_tilde(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Parse a config file's text.
///
/// # Errors
/// [`Error::Config`] for TOML errors, unknown keys or a bad account name.
pub fn parse(path: &Path, text: &str, home: Option<&Path>) -> Result<Config> {
    let config_error = |msg: String| Error::Config {
        path: path.to_path_buf(),
        msg,
    };
    let raw: RawConfig = toml::from_str(text).map_err(|e| config_error(e.to_string()))?;
    let accounts = raw
        .accounts
        .into_iter()
        .map(|(name, raw)| {
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !valid {
                return Err(config_error(format!(
                    "account name {name:?}: use letters, digits, - and _"
                )));
            }
            let security = raw.security.unwrap_or(Security::Tls);
            let currency = raw
                .currency
                .as_deref()
                .map(Currency::from_code)
                .transpose()
                .map_err(|msg| config_error(format!("account {name:?}: currency {msg}")))?;
            let account = Account {
                name: name.clone(),
                host: raw.host,
                port: raw.port.unwrap_or_else(|| security.default_port()),
                security,
                username: raw.username,
                mailbox: raw.mailbox.unwrap_or_else(|| "All Mail".to_string()),
                tls_cert: raw.tls_cert.map(|p| expand_tilde(&p, home)),
                currency,
            };
            Ok((name, account))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    Ok(Config {
        path: path.to_path_buf(),
        accounts,
    })
}

/// Read and parse the config at `path`.
///
/// # Errors
/// The file can't be read, or [`parse`] fails.
pub fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path).map_err(Error::io(path))?;
    parse(path, &text, dirs::home_dir().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[accounts.proton]
host = "127.0.0.1"
port = 1143
security = "starttls"
username = "pat@example.com"
mailbox = "All Mail"
tls_cert = "~/.config/protonmail/bridge/cert.pem"

[accounts.gmail]
host = "imap.gmail.com"
username = "pat@example.com"
"#;

    #[test]
    fn accounts_get_defaults_and_expanded_paths() {
        let config =
            parse(Path::new("c.toml"), SAMPLE, Some(Path::new("/home/pat"))).expect("parse");
        let proton = config.account("proton").expect("proton");
        assert_eq!(proton.security, Security::Starttls);
        assert_eq!(proton.port, 1143);
        assert_eq!(
            proton.tls_cert.as_deref(),
            Some(Path::new("/home/pat/.config/protonmail/bridge/cert.pem"))
        );
        let gmail = config.account("gmail").expect("gmail");
        assert_eq!((gmail.security, gmail.port), (Security::Tls, 993));
        assert_eq!(gmail.mailbox, "All Mail");
        assert_eq!(gmail.tls_cert, None);
        assert!(matches!(
            config.account("work"),
            Err(Error::UnknownAccount { .. })
        ));
    }

    #[test]
    fn plaintext_passwords_and_unknown_keys_are_refused() {
        let text = "[accounts.a]\nhost = \"h\"\nusername = \"u\"\npassword = \"x\"\n";
        let err = parse(Path::new("c.toml"), text, None).expect_err("refused");
        assert!(err.to_string().contains("password"), "{err}");
        let text = "[accounts.a]\nhost = \"h\"\nusername = \"u\"\nsecurity = \"none\"\n";
        assert!(parse(Path::new("c.toml"), text, None).is_err());
    }

    #[test]
    fn a_storefront_currency_is_read_and_checked() {
        let text = "[accounts.a]\nhost = \"h\"\nusername = \"u\"\ncurrency = \"CAD\"\n";
        let config = parse(Path::new("c.toml"), text, None).expect("parse");
        assert_eq!(
            config.account("a").expect("a").currency,
            Some(Currency("CAD".to_string()))
        );
        let config = parse(Path::new("c.toml"), SAMPLE, None).expect("parse");
        assert_eq!(config.account("gmail").expect("gmail").currency, None);
        for bad in ["cad", "CA", "CADX", "C$D", ""] {
            let text =
                format!("[accounts.a]\nhost = \"h\"\nusername = \"u\"\ncurrency = \"{bad}\"\n");
            let err = parse(Path::new("c.toml"), &text, None).expect_err(bad);
            assert!(err.to_string().contains("currency"), "{err}");
        }
    }

    #[test]
    fn account_names_are_restricted() {
        let text = "[accounts.\"a b\"]\nhost = \"h\"\nusername = \"u\"\n";
        assert!(parse(Path::new("c.toml"), text, None).is_err());
    }
}
