//! The IMAP client against an in-process fake server on loopback: STARTTLS
//! and implicit TLS, the pinned certificate, and the read-only command
//! sequence. No network.
//!
//! `tests/fixtures/tls/bridge-cert.crt` (key: `bridge-key.pkcs8`) is a
//! throwaway self-signed PEM certificate shaped like Proton Bridge's (CA:TRUE,
//! 127.0.0.1); its key protects nothing. `other-cert.crt` is a second one, for
//! the mismatch case. Not `.pem`: a common global gitignore drops `*.pem`.

mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::NaiveDate;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use ledgeline_apple_email_import::config::{Account, Security};
use ledgeline_apple_email_import::error::Error;
use ledgeline_apple_email_import::process;
use ledgeline_apple_email_import::secrets::Password;
use ledgeline_apple_email_import::source::imap::fetch;

use common::fixture;

const USER: &str = "pat@example.com";
const PASSWORD: &str = "bridge-pw \"quoted\"";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Starttls,
    Tls,
    /// Answers `STARTTLS` with `NO`.
    StarttlsRefused,
}

type Log = Arc<Mutex<Vec<String>>>;

fn logged(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn acceptor() -> TlsAcceptor {
    let cert = CertificateDer::from_pem_file(fixture("tls/bridge-cert.crt")).expect("cert");
    let key = PrivateKeyDer::from_pem_file(fixture("tls/bridge-key.pkcs8")).expect("key");
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("versions")
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .expect("server config");
    TlsAcceptor::from(Arc::new(config))
}

/// Start a one-connection fake server holding `messages` (UID, bytes).
async fn start(mode: Mode, messages: Vec<(u32, Vec<u8>)>) -> (SocketAddr, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let log: Log = Arc::default();
    let server_log = Arc::clone(&log);
    tokio::spawn(async move {
        let Ok((tcp, _)) = listener.accept().await else {
            return;
        };
        // A failed handshake or a dropped client just ends the connection.
        let _ = serve_connection(mode, tcp, &server_log, &messages).await;
    });
    (addr, log)
}

async fn serve_connection(
    mode: Mode,
    tcp: TcpStream,
    log: &Log,
    messages: &[(u32, Vec<u8>)],
) -> std::io::Result<()> {
    const GREETING: &[u8] = b"* OK [CAPABILITY IMAP4rev1 STARTTLS] Fake ready\r\n";
    if mode == Mode::Tls {
        let mut tls = acceptor().accept(tcp).await?;
        tls.write_all(GREETING).await?;
        return session(tls, log, messages).await;
    }
    let mut plain = BufReader::new(tcp);
    plain.get_mut().write_all(GREETING).await?;
    let mut line = String::new();
    loop {
        line.clear();
        if plain.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let command = line.trim_end().to_string();
        log.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(command.clone());
        let (tag, rest) = command.split_once(' ').unwrap_or((&command, ""));
        let reply = match (mode, rest.to_ascii_uppercase().as_str()) {
            (Mode::StarttlsRefused, "STARTTLS") => format!("{tag} NO STARTTLS unavailable\r\n"),
            (_, "STARTTLS") => {
                let tcp = plain.into_inner();
                let mut tcp = tcp;
                tcp.write_all(format!("{tag} OK Begin TLS\r\n").as_bytes())
                    .await?;
                let tls = acceptor().accept(tcp).await?;
                return session(tls, log, messages).await;
            }
            (_, "LOGOUT") => format!("* BYE\r\n{tag} OK LOGOUT\r\n"),
            _ => format!("{tag} BAD must STARTTLS first\r\n"),
        };
        plain.get_mut().write_all(reply.as_bytes()).await?;
    }
}

/// The authenticated part, over TLS.
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    log: &Log,
    messages: &[(u32, Vec<u8>)],
) -> std::io::Result<()> {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    while let Some(command) = lines.next_line().await? {
        log.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(command.clone());
        let (tag, rest) = command.split_once(' ').unwrap_or((&command, ""));
        let upper = rest.to_ascii_uppercase();
        let reply: Vec<u8> = if upper.starts_with("LOGIN ") {
            let expected = format!("LOGIN \"{USER}\" \"{}\"", PASSWORD.replace('"', "\\\""));
            if rest == expected {
                format!("{tag} OK LOGIN completed\r\n").into_bytes()
            } else {
                format!("{tag} NO [AUTHENTICATIONFAILED] Invalid credentials\r\n").into_bytes()
            }
        } else if upper.starts_with("EXAMINE ") {
            format!(
                "* {} EXISTS\r\n* FLAGS (\\Seen)\r\n* OK [UIDVALIDITY 7] UIDs valid\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n",
                messages.len()
            )
            .into_bytes()
        } else if upper.starts_with("UID SEARCH ") {
            let uids: Vec<String> = messages.iter().map(|(uid, _)| uid.to_string()).collect();
            format!(
                "* SEARCH {}\r\n{tag} OK SEARCH completed\r\n",
                uids.join(" ")
            )
            .into_bytes()
        } else if upper.starts_with("UID FETCH ") {
            let set = rest.split(' ').nth(2).unwrap_or_default();
            let wanted: Vec<u32> = set.split(',').filter_map(|u| u.parse().ok()).collect();
            let mut out = Vec::new();
            messages
                .iter()
                .enumerate()
                .filter(|(_, (uid, _))| wanted.contains(uid))
                .for_each(|(seq, (uid, bytes))| {
                    out.extend(
                        format!(
                            "* {} FETCH (UID {uid} BODY[] {{{}}}\r\n",
                            seq + 1,
                            bytes.len()
                        )
                        .into_bytes(),
                    );
                    out.extend(bytes);
                    out.extend(b")\r\n");
                });
            out.extend(format!("{tag} OK FETCH completed\r\n").into_bytes());
            out
        } else if upper.starts_with("LOGOUT") {
            writer
                .write_all(format!("* BYE\r\n{tag} OK LOGOUT completed\r\n").as_bytes())
                .await?;
            return Ok(());
        } else {
            format!("{tag} BAD unexpected command\r\n").into_bytes()
        };
        writer.write_all(&reply).await?;
    }
    Ok(())
}

fn account(addr: SocketAddr, security: Security, tls_cert: Option<PathBuf>) -> Account {
    Account {
        name: "fake".to_string(),
        host: addr.ip().to_string(),
        port: addr.port(),
        security,
        username: USER.to_string(),
        mailbox: "All Mail".to_string(),
        tls_cert,
        currency: None,
    }
}

fn since() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 8, 1).expect("date")
}

fn mailbox() -> Vec<(u32, Vec<u8>)> {
    [
        (11, "good/renewal-annual.eml"),
        (12, "good/itemized-mixed.eml"),
        (40, "other/subscription-renewal-notice.eml"),
    ]
    .into_iter()
    .map(|(uid, rel)| (uid, std::fs::read(fixture(rel)).expect("fixture")))
    .collect()
}

/// Commands with the tag stripped, the LOGIN password masked.
fn commands(log: &Log) -> Vec<String> {
    logged(log)
        .iter()
        .map(|line| {
            line.split_once(' ')
                .map_or(line.as_str(), |(_, rest)| rest)
                .to_string()
        })
        .map(|c| {
            if c.starts_with("LOGIN ") {
                "LOGIN …".to_string()
            } else {
                c
            }
        })
        .collect()
}

#[tokio::test]
async fn starttls_with_a_pinned_cert_fetches_read_only() {
    let (addr, log) = start(Mode::Starttls, mailbox()).await;
    let account = account(
        addr,
        Security::Starttls,
        Some(fixture("tls/bridge-cert.crt")),
    );
    let messages = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect("fetch");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].origin, "fake UID 11");
    assert_eq!(messages[0].bytes, mailbox()[0].1, "bytes arrive unchanged");

    let outcome = process(messages);
    assert_eq!(outcome.accepted.len(), 2);
    assert_eq!(
        outcome.ignored, 1,
        "the server's search is trusted, then checked"
    );

    assert_eq!(
        commands(&log),
        [
            "STARTTLS",
            "LOGIN …",
            "EXAMINE \"All Mail\"",
            "UID SEARCH SINCE 1-Aug-2026 FROM \"no_reply@email.apple.com\" SUBJECT \"Your receipt from Apple\"",
            "UID FETCH 11,12,40 BODY.PEEK[]",
            "LOGOUT",
        ]
    );
}

#[tokio::test]
async fn implicit_tls_works_the_same() {
    let (addr, log) = start(Mode::Tls, mailbox()).await;
    let account = account(addr, Security::Tls, Some(fixture("tls/bridge-cert.crt")));
    let messages = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect("fetch");
    assert_eq!(messages.len(), 3);
    let commands = commands(&log);
    assert_eq!(commands.first().map(String::as_str), Some("LOGIN …"));
    assert!(commands.iter().all(|c| !c.starts_with("SELECT")));
}

#[tokio::test]
async fn an_empty_search_fetches_nothing() {
    let (addr, log) = start(Mode::Starttls, vec![]).await;
    let account = account(
        addr,
        Security::Starttls,
        Some(fixture("tls/bridge-cert.crt")),
    );
    let messages = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect("fetch");
    assert!(messages.is_empty());
    assert!(commands(&log).iter().all(|c| !c.starts_with("UID FETCH")));
}

fn never_logged_in(log: &Log) -> bool {
    logged(log).iter().all(|line| !line.contains("LOGIN"))
}

#[tokio::test]
async fn a_different_certificate_is_refused_before_login() {
    let (addr, log) = start(Mode::Starttls, mailbox()).await;
    let account = account(
        addr,
        Security::Starttls,
        Some(fixture("tls/other-cert.crt")),
    );
    let error = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect_err("pin mismatch");
    assert!(
        matches!(error, Error::Imap(ref m) if m.contains("TLS handshake")),
        "{error}"
    );
    assert!(never_logged_in(&log));
}

#[tokio::test]
async fn a_self_signed_certificate_without_a_pin_is_refused() {
    let (addr, log) = start(Mode::Tls, mailbox()).await;
    let account = account(addr, Security::Tls, None);
    let error = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect_err("not a public CA");
    assert!(error.to_string().contains("TLS handshake"), "{error}");
    assert!(never_logged_in(&log));
}

#[tokio::test]
async fn a_refused_starttls_never_sends_the_password_in_the_clear() {
    let (addr, log) = start(Mode::StarttlsRefused, mailbox()).await;
    let account = account(
        addr,
        Security::Starttls,
        Some(fixture("tls/bridge-cert.crt")),
    );
    let error = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect_err("no STARTTLS");
    assert!(matches!(error, Error::Imap(_)), "{error}");
    assert!(never_logged_in(&log));
}

#[tokio::test]
async fn a_wrong_password_is_reported_without_echoing_it() {
    let (addr, _log) = start(Mode::Starttls, mailbox()).await;
    let account = account(
        addr,
        Security::Starttls,
        Some(fixture("tls/bridge-cert.crt")),
    );
    let error = fetch(&account, &Password::new("wrong-secret"), since())
        .await
        .expect_err("bad password");
    let message = error.to_string();
    assert!(
        message.contains("login as pat@example.com failed"),
        "{message}"
    );
    assert!(!message.contains("wrong-secret"), "{message}");
}

#[tokio::test]
async fn a_missing_pinned_cert_file_is_a_tls_error() {
    let account = account(
        "127.0.0.1:9".parse().expect("addr"),
        Security::Starttls,
        Some(fixture("tls/does-not-exist.crt")),
    );
    let error = fetch(&account, &Password::new(PASSWORD), since())
        .await
        .expect_err("no cert");
    assert!(matches!(error, Error::Tls(_)), "{error}");
}
