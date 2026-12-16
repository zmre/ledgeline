//! The flag table reports are checked against. It lives in
//! `ledgeline_core::report_options::flags`, beside the interpreter that gives
//! each flag its meaning; this module re-exports it under its old path.

pub use ledgeline_core::report_options::flags::*;
