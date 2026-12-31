//! `ledgeline-sync`: Ledgeline's bank sync and imports engine, and the
//! `ledgeline-fetcher` CLI.
//!
//! An app embeds this crate to sync without Ledgeline's server: Ledgeline
//! hosts it, and so can Ledgeline Reporter. It never depends on the `ledgeline`
//! server crate.
//!
//! # The fetcher
//!
//! REST APIs to CSV for hledger rules files. A recipe (an args file, by convention `.largs`; `@file` references
//! allowed) names a call, how to page it, where the records are, an
//! optional per-record detail call, and how to flatten records into rows.
//! The CLI writes CSV to stdout so a rules file can say
//! `source | ledgeline-fetcher @recipe.largs`.
//!
//! # As a library
//!
//! Everything the CLI does is here, for a host app such as Ledgeline:
//!
//! - recipes: [`Recipe::from_file`], [`Recipe::from_text`] (an unsaved
//!   buffer, with a base folder), [`Recipe::from_args`] (the CLI's form);
//! - runs: [`Fetcher::run`] with [`RunOptions`] (the rules file whose
//!   progress `--since=latest` reads, overrides, a [`progress`] sink), and
//!   [`Output::write_csv`] to any writer;
//! - [`Fetcher::columns`], the fields a recipe could name;
//! - [`Fetcher::date_range`], what a run would fetch, from hledger's
//!   `.latest`/`.seen` files, without fetching;
//! - logins: [`auth::Profiles`] `add`/`summaries`/`get`/`remove` with the
//!   secret passed as a value ([`auth::Secret`]), [`auth::Profile::validate`],
//!   [`Fetcher::check_login`] and [`Fetcher::remove_profile`] (which also
//!   clears the profile's cache).
//!
//! The library never prints, reads stdin, prompts or exits. Warnings come
//! back as data ([`Output::warnings`]); errors are an [`Error`] whose
//! messages never hold a secret. It needs a tokio runtime (it spawns
//! blocking keychain calls and token commands); its futures are `Send`, and
//! dropping one cancels the run cleanly. It opens its own keychain store
//! under the service `ledgeline.fetcher` and never sets keyring-core's
//! process-wide default store.
//!
//! An app depends on it with `default-features = false, features =
//! ["keychain"]`: the default `cli` feature only adds the binary's
//! argument parsing and secret prompt.
//!
//! ```no_run
//! use std::path::Path;
//! use std::sync::Arc;
//!
//! use ledgeline_sync::auth::{self, Credential, Profile, Profiles, Secret};
//! use ledgeline_sync::config::ProfileName;
//! use ledgeline_sync::progress::Progress;
//! use ledgeline_sync::{Fetcher, Recipe, RunOptions};
//!
//! # async fn in_app(secret_from_a_form: String) -> ledgeline_sync::Result<()> {
//! // The OS keychain (`auth::MemoryStore` in tests). Leave out the
//! // LEDGELINE_FETCHER_TOKEN_* environment override inside an app.
//! let profiles = Profiles::new(auth::default_store()).with_env(|_| None);
//!
//! // A login from a settings form: the secret is a value, never prompted.
//! let stripe = ProfileName("stripe".into());
//! let profile = Profile::new(
//!     "api.stripe.com",
//!     Credential::Bearer { token: Secret::new(secret_from_a_form) },
//! );
//! profile.validate()?; // point at the bad field before saving
//! profiles.add(&stripe, &profile).await?;
//!
//! let fetcher = Fetcher::new(profiles).with_cache_root("/path/to/app/cache/fetcher");
//!
//! // A recipe file, its rules file's progress, and progress events.
//! let path = Path::new("/books/imports/stripe-balance.largs");
//! let recipe = tokio::task::spawn_blocking({
//!     let path = path.to_path_buf();
//!     move || Recipe::from_file(&path, &[])
//! })
//! .await
//! .expect("recipe task")?;
//! let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Progress>();
//! let opts = RunOptions::for_recipe_file(path).with_progress(move |p| {
//!     let _ = tx.send(p.clone());
//! });
//! let range = fetcher.date_range(&recipe, &opts).await?;
//! println!("fetching {:?} to {}", range.start, range.until);
//!
//! // On a multi-thread runtime; aborting the task cancels the run.
//! let run = tokio::spawn({
//!     let fetcher = fetcher.clone();
//!     async move { fetcher.run(&recipe, &opts).await }
//! });
//! while let Some(progress) = rx.recv().await {
//!     println!("{progress:?}");
//! }
//! let output = run.await.expect("run task")?;
//! output.warnings.iter().for_each(|w| eprintln!("warning: {w}"));
//! let mut csv = Vec::new();
//! output.write_csv(&mut csv)?;
//! # Ok(())
//! # }
//! ```

// Not std's, which panics once nobody reads stderr.
#[macro_use(eprintln)]
extern crate ledgeline_core;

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
pub mod progress;
pub mod recipe;
pub mod runner;
pub mod shape;
pub mod since;
pub mod spec;
pub mod template;
pub mod window;
pub mod zone;

pub use config::Recipe;
pub use engine::{Columns, DateRange, Fetcher, Field, KnownHosts, Output, RunOptions};
pub use error::{Error, Result};
pub use progress::{Progress, ProgressSink, WaitReason};
