//! UniFFI's Swift-bindings generator, pinned to this crate's uniffi version.
//! Run over the built staticlib in library mode, it writes the Swift of both
//! this crate and the ledgeline-ffi types it uses (`LedgelineResponse`,
//! `Header`, `MobileError`, `FileCoordinator`, `RefreshOutcome`):
//!
//! ```text
//! cargo run -p invoicer-ffi --features bindgen --bin uniffi-bindgen -- \
//!     generate --library target/aarch64-apple-ios/release/libinvoicer_ffi.a \
//!     --language swift --out-dir apple/ios/Generated/Invoicer
//! ```

fn main() {
    uniffi::uniffi_bindgen_main();
}
