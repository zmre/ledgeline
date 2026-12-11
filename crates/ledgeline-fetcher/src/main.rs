//! The `ledgeline-fetcher` CLI.
//!
//! - `ledgeline-fetcher @x.largs [more recipe flags]`: CSV on stdout,
//!   warnings on stderr. This is the form a rules file runs
//!   (`source | ledgeline-fetcher @x.largs`), so it takes no subcommand.
//! - `ledgeline-fetcher columns @x.largs`: the fields a recipe can use.
//! - `ledgeline-fetcher auth add|list|remove`: credential profiles.
//!
//! Only a first argument of exactly `columns` or `auth` (or a help/version
//! flag) is a subcommand; everything else is a recipe. Output is buffered
//! and written only on success, so a failed run never leaves a partial CSV
//! for hledger to import.

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use ledgeline_fetcher::auth::{self, Credential, Profile, Profiles, Secret};
use ledgeline_fetcher::cache::Cache;
use ledgeline_fetcher::config::{CacheSettings, ProfileName};
use ledgeline_fetcher::{Error, Fetcher, Recipe, Result, RunOptions, since};

const NAME: &str = "ledgeline-fetcher";

#[derive(Debug, Parser)]
#[command(
    name = NAME,
    version,
    about = "REST API calls to CSV for hledger rules files",
    override_usage = "ledgeline-fetcher @RECIPE.largs [RECIPE FLAGS...]\n       \
                      ledgeline-fetcher columns @RECIPE.largs [RECIPE FLAGS...]\n       \
                      ledgeline-fetcher auth add|list|remove ...",
    after_help = "A rules file runs it as `source | ledgeline-fetcher @RECIPE.largs`. \
                  See the crate README for the recipe flags."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the fields a recipe can name in --columns, with sample values
    /// from one live page.
    Columns {
        /// The recipe: `@x.largs` and any extra flags.
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        recipe: Vec<String>,
    },
    /// Manage credential profiles (kept in the OS keychain).
    #[command(subcommand)]
    Auth(AuthCommand),
}

#[derive(Debug, Subcommand)]
enum AuthCommand {
    /// Add or replace a profile. Secrets are read from a hidden prompt, or
    /// from stdin when it isn't a terminal; never from arguments.
    Add {
        name: String,
        #[arg(long, value_enum)]
        kind: Kind,
        /// The only host the credential is ever sent to (`api.github.com`,
        /// or `host:port`).
        #[arg(long)]
        host: String,
        /// For `--kind header`: the header name (`X-Api-Key`).
        #[arg(long)]
        header_name: Option<String>,
        /// For `--kind basic`: the user name.
        #[arg(long)]
        username: Option<String>,
        /// For `--kind command`: a program whose output is the token, split
        /// on whitespace and run without a shell (`gh auth token`).
        #[arg(long)]
        command: Option<String>,
    },
    /// List profile names with their kind and host.
    List,
    /// Remove a profile and its cached responses.
    Remove { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Kind {
    Bearer,
    Header,
    Basic,
    Command,
}

/// What a command produced, written by `main` after the runtime is done.
#[derive(Debug, Default)]
struct Done {
    stdout: Vec<u8>,
    warnings: Vec<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(args) {
        Ok(done) => {
            done.warnings
                .iter()
                .for_each(|w| eprintln!("{NAME}: warning: {w}"));
            match std::io::stdout().lock().write_all(&done.stdout) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{NAME}: writing output: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(Exit::Error(e)) => {
            eprintln!("{NAME}: {e}");
            ExitCode::FAILURE
        }
        Err(Exit::Clap(e)) => {
            // Help and version go to stdout with success.
            let code = if e.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
            // Nothing more to do if even printing the usage fails.
            let _ = e.print();
            code
        }
    }
}

enum Exit {
    Error(Error),
    Clap(clap::Error),
}

impl From<Error> for Exit {
    fn from(e: Error) -> Self {
        Exit::Error(e)
    }
}

fn is_subcommand(first: &str) -> bool {
    matches!(
        first,
        "columns" | "auth" | "help" | "-h" | "--help" | "-V" | "--version"
    )
}

fn run(args: Vec<String>) -> std::result::Result<Done, Exit> {
    let Some(first) = args.first() else {
        return Err(Exit::Clap(
            clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "give a recipe (`@x.largs`) or a subcommand\n",
            )
            .with_cmd(&<Cli as clap::CommandFactory>::command()),
        ));
    };
    if !is_subcommand(first) {
        return Ok(runtime()?.block_on(fetch(args))?);
    }
    let cli =
        Cli::try_parse_from(std::iter::once(NAME.to_string()).chain(args)).map_err(Exit::Clap)?;
    match cli.command {
        Command::Columns { recipe } => Ok(runtime()?.block_on(columns(recipe))?),
        Command::Auth(AuthCommand::Add {
            name,
            kind,
            host,
            header_name,
            username,
            command,
        }) => {
            // Prompting blocks, so it happens before the runtime starts.
            let credential = credential(kind, &name, header_name, username, command)?;
            let profile = Profile::new(host, credential);
            Ok(runtime()?.block_on(async move {
                profiles()
                    .add(&ProfileName(name.clone()), &profile)
                    .await
                    .map(|()| Done {
                        stdout: format!("added profile {name} for {}\n", profile.host).into_bytes(),
                        ..Done::default()
                    })
            })?)
        }
        Command::Auth(AuthCommand::List) => Ok(runtime()?.block_on(list_profiles())?),
        Command::Auth(AuthCommand::Remove { name }) => {
            Ok(runtime()?.block_on(remove_profile(ProfileName(name)))?)
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(Error::from)
}

fn profiles() -> Profiles {
    Profiles::new(auth::default_store())
}

fn cwd() -> Result<PathBuf> {
    std::env::current_dir().map_err(Error::from)
}

/// The rules file of the first `@file` argument: `x.largs` → `x.rules`.
fn rules_file(args: &[String], cwd: &Path) -> Option<PathBuf> {
    args.iter()
        .find_map(|a| a.strip_prefix('@'))
        .filter(|p| !p.is_empty())
        .map(|p| since::rules_file_for(&cwd.join(p)))
}

async fn fetch(args: Vec<String>) -> Result<Done> {
    let cwd = cwd()?;
    let recipe = Recipe::from_args(&args, &cwd)?;
    let opts = RunOptions {
        rules_file: rules_file(&args, &cwd),
        ..RunOptions::default()
    };
    let output = Fetcher::new(profiles()).run(&recipe, &opts).await?;
    Ok(Done {
        stdout: output.to_csv()?,
        warnings: output.warnings,
    })
}

async fn columns(args: Vec<String>) -> Result<Done> {
    let cwd = cwd()?;
    let recipe = Recipe::from_args(&args, &cwd)?;
    let opts = RunOptions {
        rules_file: rules_file(&args, &cwd),
        ..RunOptions::default()
    };
    let found = Fetcher::new(profiles()).columns(&recipe, &opts).await?;
    let width = found
        .fields
        .iter()
        .map(|f| f.path.len() + 2)
        .max()
        .unwrap_or(0);
    let lines: String = found
        .fields
        .iter()
        .map(|f| {
            let mark = if f.in_spec { "" } else { " *" };
            let sample = f.sample.as_deref().map(one_line).unwrap_or_default();
            format!("{:width$}{sample}\n", format!("{}{mark}", f.path))
        })
        .collect();
    let note = "# field  sample value (* = not in the spec)\n";
    Ok(Done {
        stdout: format!("{note}{lines}").into_bytes(),
        warnings: found.warnings,
    })
}

/// A sample on one short line.
fn one_line(s: &str) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(60) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

fn credential(
    kind: Kind,
    name: &str,
    header_name: Option<String>,
    username: Option<String>,
    command: Option<String>,
) -> Result<Credential> {
    let need = |flag: &str, v: Option<String>| {
        v.filter(|s| !s.trim().is_empty())
            .ok_or_else(|| Error::Auth(format!("--kind {kind:?} needs --{flag}").to_lowercase()))
    };
    match kind {
        Kind::Bearer => Ok(Credential::Bearer {
            token: read_secret(&format!("Token for {name}: "))?,
        }),
        Kind::Header => Ok(Credential::Header {
            name: need("header-name", header_name)?,
            value: read_secret(&format!("Header value for {name}: "))?,
        }),
        Kind::Basic => Ok(Credential::Basic {
            username: need("username", username)?,
            password: read_secret(&format!("Password for {name}: "))?,
        }),
        Kind::Command => Ok(Credential::Command {
            argv: need("command", command)?
                .split_whitespace()
                .map(str::to_string)
                .collect(),
        }),
    }
}

/// A hidden prompt on a terminal; otherwise all of stdin, trimmed.
fn read_secret(prompt: &str) -> Result<Secret> {
    let raw = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(prompt)?
    } else {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    };
    let secret = raw.trim().to_string();
    if secret.is_empty() {
        Err(Error::Auth("no secret given".to_string()))
    } else {
        Ok(Secret::new(secret))
    }
}

async fn list_profiles() -> Result<Done> {
    let store = profiles();
    let names = store.list().await?;
    let lines = futures::future::try_join_all(names.iter().map(|n| store.get(n))).await?;
    let text: String = names
        .iter()
        .zip(lines)
        .map(|(n, p)| match p {
            Some(p) => format!("{}\t{}\t{}\n", n.0, kind_of(&p.credential), p.host),
            None => format!("{}\t(missing)\n", n.0),
        })
        .collect();
    Ok(Done {
        stdout: text.into_bytes(),
        ..Done::default()
    })
}

fn kind_of(c: &Credential) -> &'static str {
    match c {
        Credential::Bearer { .. } => "bearer",
        Credential::Header { .. } => "header",
        Credential::Basic { .. } => "basic",
        Credential::Command { .. } => "command",
        _ => "other",
    }
}

async fn remove_profile(name: ProfileName) -> Result<Done> {
    profiles().remove(&name).await?;
    if let Some(cache) = Cache::from_settings(&CacheSettings::default()) {
        cache.remove_profile(&name).await?;
    }
    Ok(Done {
        stdout: format!("removed profile {}\n", name.0).into_bytes(),
        ..Done::default()
    })
}
