//! ledgeline-ffi — the UniFFI surface the Apple Swift shell links.
//!
//! Built as the `libledgeline_ffi.a` staticlib an iOS app links; the Swift
//! bindings are generated from it with `uniffi-bindgen` (proc-macros, no UDL).
//! See `README.md` for the contract with the Swift side.
//!
//! Two halves:
//!
//! - **Storage, always compiled** (depends on `ledgeline-core` alone):
//!   [`CoordinatedVault`] — a granted folder read with `std::fs` and written
//!   through the app's [`FileCoordinator`], with iCloud's not-downloaded files
//!   reported as such, and what the user located outside it ([`located`]) —
//!   and [`SingleFileVault`] for one file opened in place, plus the fail-fast
//!   [`iopolicy`] for dataless files.
//! - **The transport, with the `transport` feature**: what any in-process
//!   app needs and nothing app-specific — the background runtime
//!   ([`mobile::runtime`]), custom-scheme requests in and streamed responses
//!   out ([`mobile::transport`]), the record of what the vault could not
//!   serve ([`mobile::tracking`]), and the shared error and refresh types
//!   ([`MobileError`], [`RefreshOutcome`]). The invoicer's iOS crate (`invoicer-ffi`)
//!   builds on this without pulling in Ledgeline's server.
//! - **The app, with the `mobile` feature** (`transport` plus Ledgeline's
//!   server, [`mobile`]): [`mobile::LedgelineApp`], the desktop server's router
//!   run in-process behind the app's custom-scheme handler.
//!
//! The UniFFI exports are Apple targets only (`target_vendor = "apple"`, so
//! macOS too — which is where the host tests exercise them). Elsewhere the
//! crate is plain Rust, so `cargo build --workspace` and its tests work on any
//! host. Platform `cfg`s live here, never in core.

#[cfg(target_vendor = "apple")]
uniffi::setup_scaffolding!();

mod coordinated_vault;
pub mod coordinator;
pub mod iopolicy;
pub mod located;
mod single_file;

/// The shared transport always; Ledgeline's app with `mobile`.
#[cfg(feature = "transport")]
pub mod mobile;

pub use coordinated_vault::{CoordinatedVault, is_dataless};
pub use coordinator::{CoordinatorError, FileCoordinator};
pub use located::{LocateItem, LocateKind};
#[cfg(feature = "transport")]
pub use mobile::printing::{HostError, PaperSize, PrintRequest, PrintResult};
#[cfg(feature = "transport")]
pub use mobile::{Header, LedgelineResponse, MobileError, RefreshOutcome};
pub use single_file::SingleFileVault;
