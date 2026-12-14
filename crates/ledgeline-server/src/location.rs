//! Where the open journal lives: [`JournalLocation`], now in `ledgeline-core`
//! so bank sync (`ledgeline-sync`) can read the books through it in any host.
//! What stays here is its refusal as this crate's error.

pub use ledgeline_core::location::{JournalLocation, NoLocalPath};

use crate::error::AppError;

impl From<NoLocalPath> for AppError {
    fn from(refusal: NoLocalPath) -> Self {
        Self::BadRequest(refusal.to_string())
    }
}

/// Why an operation that runs an external program cannot run here.
pub(crate) fn no_local_path(needed_by: &str) -> AppError {
    NoLocalPath::new(needed_by).into()
}
