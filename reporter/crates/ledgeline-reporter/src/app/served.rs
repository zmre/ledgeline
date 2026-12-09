//! The report texts the editors were handed, by path and revision token
//! (decisions 2026-12-09, item 2). An editor echoes only the token; when the
//! file has changed since, this memory gives back the text the token named,
//! so the server can tell a change only snapshot writes made (not a
//! conflict: `reporter_core::edit::rebase`) from a real one.
//!
//! Memory only, small and bounded: the newest texts win, and a forgotten one
//! just means the save answers `409` as before.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use ledgeline_core::vault::VaultPath;

/// At most this many texts are kept…
const MAX_TEXTS: usize = 32;
/// …and at most this many bytes of them.
const MAX_BYTES: usize = 32 << 20;

/// Texts served to editors, newest last.
#[derive(Debug, Default)]
pub(crate) struct ServedTexts {
    texts: Mutex<VecDeque<Served>>,
}

#[derive(Debug)]
struct Served {
    path: String,
    token: String,
    text: Arc<str>,
}

impl ServedTexts {
    /// Remember that `text` (revision `token`) of `path` went to an editor.
    pub(crate) fn remember(&self, path: &VaultPath, token: &str, text: &str) {
        let mut texts = self.texts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = texts
            .iter()
            .position(|s| s.token == token && s.path == path.as_str())
        {
            let served = texts.remove(at).expect("found");
            texts.push_back(served);
            return;
        }
        texts.push_back(Served {
            path: path.to_string(),
            token: token.to_string(),
            text: Arc::from(text),
        });
        let mut bytes: usize = texts.iter().map(|s| s.text.len()).sum();
        while texts.len() > MAX_TEXTS || (bytes > MAX_BYTES && texts.len() > 1) {
            if let Some(old) = texts.pop_front() {
                bytes -= old.text.len();
            }
        }
    }

    /// The text of `path` at revision `token`, if an editor was handed it.
    pub(crate) fn recall(&self, path: &VaultPath, token: &str) -> Option<Arc<str>> {
        self.texts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .rev()
            .find(|s| s.token == token && s.path == path.as_str())
            .map(|s| Arc::clone(&s.text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_by_path_and_token_and_forgets_the_oldest() {
        let served = ServedTexts::default();
        let a = VaultPath::new("a.md").unwrap();
        let b = VaultPath::new("b.md").unwrap();
        served.remember(&a, "t1", "one");
        served.remember(&b, "t1", "other");
        assert_eq!(served.recall(&a, "t1").as_deref(), Some("one"));
        assert_eq!(served.recall(&b, "t1").as_deref(), Some("other"));
        assert_eq!(served.recall(&a, "t2"), None);
        for n in 0..MAX_TEXTS {
            served.remember(&b, &format!("n{n}"), "x");
        }
        assert_eq!(served.recall(&a, "t1"), None);
        assert!(served.recall(&b, &format!("n{}", MAX_TEXTS - 1)).is_some());
    }

    #[test]
    fn a_text_over_the_byte_budget_pushes_older_ones_out() {
        let served = ServedTexts::default();
        let a = VaultPath::new("a.md").unwrap();
        served.remember(&a, "small", "x");
        served.remember(&a, "big", &"y".repeat(MAX_BYTES));
        assert_eq!(served.recall(&a, "small"), None);
        assert!(served.recall(&a, "big").is_some());
    }
}
