//! Progress for a host app's UI: pages fetched, details done (and how many
//! came from the cache), and waits for rate limits or retries.
//!
//! Hand a [`ProgressSink`] to [`crate::RunOptions::progress`]. It is called
//! on the task doing the work, so keep it quick: send the event down a
//! channel rather than drawing from it.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// Pacing waits shorter than this aren't reported: at `--rate=20/s` every
/// request waits 50 ms, which is no news.
pub const MIN_REPORTED_WAIT: Duration = Duration::from_secs(1);

/// One step of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Progress {
    /// A page of the list call arrived. Both counts are for the whole run
    /// so far; `records` is before dropping repeats and out-of-range dates.
    Page { pages: usize, records: usize },
    /// One record's detail call is done: `done` of `total`, `cached` of
    /// them answered from the detail cache (fresh, or confirmed by a 304).
    Detail {
        done: usize,
        total: usize,
        cached: usize,
    },
    /// The client is waiting before its next request.
    Waiting {
        duration: Duration,
        reason: WaitReason,
    },
}

/// Why the client waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WaitReason {
    /// `--rate`, or a quota the server said is spent until a reset time.
    RateLimit,
    /// The server answered "later" (429, 5xx, a rate-limit 403) or the
    /// connection failed; the request is tried again after the wait.
    Retry,
}

/// Where progress goes: any `Fn(&Progress)` that can be shared across
/// threads.
#[derive(Clone)]
pub struct ProgressSink(Arc<dyn Fn(&Progress) + Send + Sync>);

impl ProgressSink {
    #[must_use]
    pub fn new(f: impl Fn(&Progress) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub(crate) fn emit(&self, progress: Progress) {
        (self.0)(&progress);
    }
}

impl fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProgressSink")
    }
}
