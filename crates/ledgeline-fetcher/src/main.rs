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
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use ledgeline_fetcher::auth::{
    self, Credential, Profile, ProfileStatus, ProfileSummary, Profiles, Secret,
};
use ledgeline_fetcher::config::ProfileName;
use ledgeline_fetcher::oauth::{ClientAuth, ClientCredentials, TokenMethod};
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
        #[command(flatten)]
        oauth: Box<OAuthArgs>,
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
    /// OAuth 2.0 client credentials; the client secret is prompted for.
    ClientCredentials,
}

/// The `--kind client-credentials` flags.
#[derive(Debug, clap::Args)]
struct OAuthArgs {
    /// The OAuth client id.
    #[arg(long)]
    client_id: Option<String>,
    /// Where access tokens come from. Must be https, and on --host unless
    /// --token-host names its host.
    #[arg(long)]
    token_url: Option<String>,
    /// The scopes to ask for, space-separated, as the API names them.
    #[arg(long)]
    scope: Option<String>,
    /// How the client id and secret are sent: an HTTP Basic header (the
    /// default) or the form body.
    #[arg(long, value_enum, default_value_t = TokenAuth::Basic)]
    token_auth: TokenAuth,
    /// How the token is asked for: a form POST (the default), or a GET with
    /// grant_type and scope in the query, as TriNet wants. GET needs
    /// --token-auth basic.
    #[arg(long, value_enum, default_value_t = TokenHttpMethod::Post)]
    token_method: TokenHttpMethod,
    /// The token URL's host, when it isn't --host. The client secret is
    /// sent there; nothing else is.
    #[arg(long)]
    token_host: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TokenAuth {
    Basic,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TokenHttpMethod {
    Get,
    Post,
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
            oauth,
        }) => {
            precheck(kind, &host, &oauth)?;
            // Prompting blocks, so it happens before the runtime starts.
            let credential = credential(kind, &name, header_name, username, command, &oauth)?;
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

async fn fetch(args: Vec<String>) -> Result<Done> {
    let cwd = cwd()?;
    let recipe = Recipe::from_args(&args, &cwd)?;
    let opts = RunOptions {
        rules_file: since::rules_file_for_args(&args, &cwd),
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
        rules_file: since::rules_file_for_args(&args, &cwd),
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

/// `need("flag", value)`: the value, or an error naming the flag `kind`
/// needs.
fn need(kind: Kind, flag: &str, value: Option<String>) -> Result<String> {
    let kind = kind
        .to_possible_value()
        .map(|v| v.get_name().to_string())
        .unwrap_or_default();
    value
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::Auth(format!("--kind {kind} needs --{flag}")))
}

/// Check the client-credentials flags before prompting, so a typo in the
/// token URL doesn't cost a paste of the secret.
fn precheck(kind: Kind, host: &str, oauth: &OAuthArgs) -> Result<()> {
    if kind != Kind::ClientCredentials {
        return Ok(());
    }
    let creds = oauth_credentials(
        oauth,
        need(kind, "client-id", oauth.client_id.clone())?,
        need(kind, "token-url", oauth.token_url.clone())?,
        Secret::new(""),
    );
    creds
        .checked_token_url(&host.to_ascii_lowercase())
        .map(|_| ())
}

fn oauth_credentials(
    oauth: &OAuthArgs,
    client_id: String,
    token_url: String,
    client_secret: Secret,
) -> ClientCredentials {
    ClientCredentials {
        client_id,
        client_secret,
        token_url,
        scope: oauth.scope.clone().filter(|s| !s.trim().is_empty()),
        client_auth: match oauth.token_auth {
            TokenAuth::Basic => ClientAuth::Basic,
            TokenAuth::Body => ClientAuth::Body,
        },
        token_method: match oauth.token_method {
            TokenHttpMethod::Get => TokenMethod::Get,
            TokenHttpMethod::Post => TokenMethod::Post,
        },
        token_host: oauth.token_host.clone().map(|h| h.to_ascii_lowercase()),
    }
}

fn credential(
    kind: Kind,
    name: &str,
    header_name: Option<String>,
    username: Option<String>,
    command: Option<String>,
    oauth: &OAuthArgs,
) -> Result<Credential> {
    let need = |flag: &str, v: Option<String>| need(kind, flag, v);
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
        Kind::Command => Ok(Credential::command(&need("command", command)?)),
        Kind::ClientCredentials => {
            let client_id = need("client-id", oauth.client_id.clone())?;
            let token_url = need("token-url", oauth.token_url.clone())?;
            let secret = read_secret(&format!("Client secret for {name}: "))?;
            Ok(Credential::ClientCredentials(oauth_credentials(
                oauth, client_id, token_url, secret,
            )))
        }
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
    let text: String = profiles()
        .summaries()
        .await?
        .iter()
        .map(summary_line)
        .collect();
    Ok(Done {
        stdout: text.into_bytes(),
        ..Done::default()
    })
}

/// One `auth list` line: name, kind and host, never a secret.
fn summary_line(s: &ProfileSummary) -> String {
    let name = &s.name.0;
    match &s.status {
        ProfileStatus::Stored { kind, host } => format!("{name}\t{kind}\t{host}\n"),
        ProfileStatus::Missing => format!("{name}\t(missing)\n"),
        ProfileStatus::Damaged => {
            format!("{name}\tdamaged — run `auth remove {name}` and add it again\n")
        }
        _ => format!("{name}\t(unknown)\n"),
    }
}

async fn remove_profile(name: ProfileName) -> Result<Done> {
    Fetcher::new(profiles()).remove_profile(&name).await?;
    Ok(Done {
        stdout: format!("removed profile {}\n", name.0).into_bytes(),
        ..Done::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_fetcher::auth::CredentialKind;

    #[test]
    fn auth_list_lines() {
        let line = |name: &str, status| {
            summary_line(&ProfileSummary {
                name: ProfileName(name.into()),
                status,
            })
        };
        assert_eq!(
            line(
                "gh",
                ProfileStatus::Stored {
                    kind: CredentialKind::Command,
                    host: "api.github.com".into()
                }
            ),
            "gh\tcommand\tapi.github.com\n"
        );
        assert_eq!(line("gone", ProfileStatus::Missing), "gone\t(missing)\n");
        assert_eq!(
            line("stripe", ProfileStatus::Damaged),
            "stripe\tdamaged — run `auth remove stripe` and add it again\n"
        );
    }
}
