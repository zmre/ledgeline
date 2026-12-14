//! Where emails come from: an IMAP mailbox ([`imap`]), or local files — a
//! folder of `.eml` ([`dir`]) or an mbox ([`mbox`]).

pub mod dir;
#[cfg(feature = "imap")]
pub mod imap;
pub mod mbox;
#[cfg(feature = "imap")]
mod tls;

/// One email's raw bytes and where they came from (for messages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMessage {
    /// A file path, `path#3` for the third message of an mbox, or
    /// `account UID 42` for IMAP.
    pub origin: String,
    pub bytes: Vec<u8>,
}
