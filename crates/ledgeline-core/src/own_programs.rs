//! The programs this process has running as tools of its own: hledger, and what
//! a fetcher asks for a token.
//!
//! Being its child says less: an editor the app opened for the user is one too,
//! and may hold text nobody has saved. Only what is listed here may be stopped
//! to get it out of the way.

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn running() -> MutexGuard<'static, BTreeSet<u32>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A tool of ours is running, for as long as this is kept.
#[derive(Debug)]
pub struct Running(u32);

impl Running {
    /// The process `id` is one. Drop the answer once it has been waited for: its
    /// number can then be another program's.
    #[must_use]
    pub fn new(id: u32) -> Self {
        running().insert(id);
        Self(id)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// Whether the process `id` is a tool of ours.
#[must_use]
pub fn is_running(id: u32) -> bool {
    running().contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_ours_until_it_has_been_waited_for() {
        // No process has this number.
        let id = u32::MAX;
        assert!(!is_running(id));
        let tool = Running::new(id);
        assert!(is_running(id));
        drop(tool);
        assert!(!is_running(id));
    }
}
