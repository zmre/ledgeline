//! An mbox file: Mail.app's "Export Mailbox…" (the `mbox` file inside the
//! exported `.mbox` folder) or a Google Takeout export. Split by
//! mail-parser, which also undoes `>From ` quoting.

use std::io::BufReader;
use std::path::Path;

use mail_parser::mailbox::mbox::MessageIterator;

use super::RawMessage;
use crate::error::{Error, Result};

/// Whether `bytes` look like an mbox rather than a single message.
#[must_use]
pub fn looks_like_mbox(bytes: &[u8]) -> bool {
    bytes.starts_with(b"From ")
}

/// Every message in the mbox at `path`, whose contents are `bytes`.
///
/// # Errors
/// The mbox could not be split.
pub fn split(path: &Path, bytes: &[u8]) -> Result<Vec<RawMessage>> {
    MessageIterator::new(BufReader::new(bytes))
        .enumerate()
        .map(|(index, message)| {
            message
                .map(|m| RawMessage {
                    origin: format!("{}#{}", path.display(), index + 1),
                    bytes: m.unwrap_contents(),
                })
                .map_err(Error::io(path))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_split_and_numbered() {
        let mbox = b"From a@example.com Sat Jan  3 01:05:34 1996\nSubject: one\n\nbody\n>From the start\n\nFrom b@example.com Sat Jan  3 01:05:34 1996\nSubject: two\n\nbody two\n";
        let messages = split(Path::new("x.mbox"), mbox).expect("split");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].origin, "x.mbox#1");
        assert!(String::from_utf8_lossy(&messages[0].bytes).contains("\nFrom the start"));
        assert!(String::from_utf8_lossy(&messages[1].bytes).contains("Subject: two"));
        assert!(looks_like_mbox(mbox));
        assert!(!looks_like_mbox(b"Subject: x\n\n"));
    }
}
