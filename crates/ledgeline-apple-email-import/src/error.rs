//! Errors. [`ReceiptError`] is why one receipt was rejected (the run goes on
//! without it); [`Error`] is why the run itself failed.

use std::path::PathBuf;

use crate::receipt::Cents;
#[cfg(feature = "imap")]
use crate::secrets::SecretError;

/// Why one receipt email was not turned into rows.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReceiptError {
    #[error("not a readable email")]
    NotMime,
    #[error("the email has no HTML part")]
    NoHtml,
    #[error("the HTML matches neither receipt layout")]
    UnknownLayout,
    #[error("no {0} found")]
    Missing(&'static str),
    #[error("unreadable {field}: {value:?}")]
    Bad { field: &'static str, value: String },
    #[error("not supported yet: {0}")]
    Unsupported(String),
    #[error("no line items")]
    NoItems,
    #[error("items add up to {items}, but the subtotal is {subtotal}")]
    ItemsNotSubtotal { items: Cents, subtotal: Cents },
    #[error("subtotal {subtotal} + tax {tax} is not the total {total}")]
    TotalMismatch {
        subtotal: Cents,
        tax: Cents,
        total: Cents,
    },
}

impl ReceiptError {
    pub(crate) fn bad(field: &'static str, value: impl Into<String>) -> Self {
        ReceiptError::Bad {
            field,
            value: value.into(),
        }
    }
}

/// Why a run failed as a whole.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}: {msg}", path.display())]
    Config { path: PathBuf, msg: String },
    #[error("no account {name:?} in {}", path.display())]
    UnknownAccount { name: String, path: PathBuf },
    #[error(
        "no password in the keychain for account {0:?}; run `ledgeline-apple-email-import auth set {0}`"
    )]
    NoPassword(String),
    #[cfg(feature = "imap")]
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error("IMAP: {0}")]
    Imap(String),
    #[error("TLS: {0}")]
    Tls(String),
    #[error("writing CSV: {0}")]
    Csv(String),
    #[error("{0}")]
    Usage(String),
}

impl Error {
    pub fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Error {
        let path = path.into();
        move |source| Error::Io { path, source }
    }
}

#[cfg(feature = "imap")]
impl From<async_imap::error::Error> for Error {
    fn from(error: async_imap::error::Error) -> Self {
        Error::Imap(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
