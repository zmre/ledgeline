//! `ledgeline-fetcher`: REST APIs to CSV for hledger rules files.
//!
//! A recipe (an args file, by convention `.largs`; `@file` references
//! allowed) names a call, how to page it, where the records are, an
//! optional per-record detail call, and how to flatten records into rows. The CLI writes CSV to stdout so a rules
//! file can say `source | ledgeline-fetcher @recipe.largs`.

pub mod args;
pub mod auth;
pub mod cache;
pub mod config;
pub mod csv_out;
pub mod engine;
pub mod error;
pub mod http;
pub mod jsonpath;
pub mod oauth;
pub mod paging;
pub mod recipe;
pub mod shape;
pub mod since;
pub mod spec;
pub mod template;
pub mod window;

pub use config::Recipe;
pub use engine::{Fetcher, Output, RunOptions};
pub use error::{Error, Result};
