//! Local inputs: `.eml` files, folders of them (searched recursively, so a
//! Mail.app `.mbox` export folder works too), and mbox files.

use std::path::{Path, PathBuf};

use super::{RawMessage, mbox};
use crate::error::{Error, Result};

/// A file a folder walk picks up: `*.eml`, `*.mbox`, or a file named `mbox`
/// (what Mail.app puts inside an exported `Name.mbox` folder).
fn is_mail_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name == "mbox" || name.ends_with(".eml") || name.ends_with(".mbox")
}

/// Every mail file under `dir`, sorted, hidden entries skipped.
fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut entries = std::fs::read_dir(dir)
        .map_err(Error::io(dir))?
        .map(|entry| entry.map(|e| e.path()).map_err(Error::io(dir)))
        .collect::<Result<Vec<_>>>()?;
    entries.sort();
    entries
        .into_iter()
        .filter(|path| {
            !path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .map(|path| {
            if path.is_dir() {
                walk(&path)
            } else if is_mail_file(&path) {
                Ok(vec![path])
            } else {
                Ok(vec![])
            }
        })
        .collect::<Result<Vec<_>>>()
        .map(|nested| nested.into_iter().flatten().collect())
}

/// One file: an mbox (starts with `From `) or a single message.
fn read_file(path: &Path) -> Result<Vec<RawMessage>> {
    let bytes = std::fs::read(path).map_err(Error::io(path))?;
    if mbox::looks_like_mbox(&bytes) {
        mbox::split(path, &bytes)
    } else {
        Ok(vec![RawMessage {
            origin: path.display().to_string(),
            bytes,
        }])
    }
}

/// Every message in `inputs`: files as given, folders walked.
///
/// # Errors
/// An input can't be read.
pub fn read_inputs(inputs: &[PathBuf]) -> Result<Vec<RawMessage>> {
    inputs
        .iter()
        .map(|input| {
            if input.is_dir() {
                walk(input)?
                    .iter()
                    .map(|path| read_file(path))
                    .collect::<Result<Vec<_>>>()
                    .map(|nested| nested.into_iter().flatten().collect())
            } else {
                read_file(input)
            }
        })
        .collect::<Result<Vec<Vec<_>>>>()
        .map(|nested| nested.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_walked_for_mail_files_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("b.eml"), "Subject: b\n\nx\n").expect("write");
        std::fs::write(root.join("a.eml"), "Subject: a\n\nx\n").expect("write");
        std::fs::write(root.join("notes.txt"), "no").expect("write");
        std::fs::write(root.join(".hidden.eml"), "Subject: h\n\nx\n").expect("write");
        let export = root.join("Receipts.mbox");
        std::fs::create_dir(&export).expect("mkdir");
        std::fs::write(
            export.join("mbox"),
            "From x Sat Jan  3 01:05:34 1996\nSubject: m1\n\nx\n\nFrom y Sat Jan  3 01:05:34 1996\nSubject: m2\n\ny\n",
        )
        .expect("write");
        std::fs::write(export.join("Info.plist"), "<plist/>").expect("write");

        let messages = read_inputs(&[root.to_path_buf()]).expect("read");
        let subjects: Vec<String> = messages
            .iter()
            .map(|m| {
                String::from_utf8_lossy(&m.bytes)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert_eq!(
            subjects,
            ["Subject: m1", "Subject: m2", "Subject: a", "Subject: b"]
        );
    }

    #[test]
    fn a_missing_input_is_an_error() {
        assert!(read_inputs(&[PathBuf::from("/nonexistent/x.eml")]).is_err());
    }
}
