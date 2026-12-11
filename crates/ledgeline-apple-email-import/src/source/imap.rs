//! Fetching receipts over IMAP, read-only.
//!
//! `EXAMINE` (never `SELECT`), `UID SEARCH SINCE … FROM … SUBJECT …` so only
//! receipts are downloaded, then `UID FETCH … BODY.PEEK[]`, which leaves
//! them unread. Implicit TLS (993) or STARTTLS (Proton Bridge on 1143); the
//! STARTTLS upgrade drops anything the server sent before the handshake.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use async_imap::Client;
use chrono::NaiveDate;
use futures::TryStreamExt;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::RawMessage;
use super::tls::client_config;
use crate::config::{Account, Security};
use crate::error::{Error, Result};
use crate::parse::{RECEIPT_SENDER, RECEIPT_SUBJECT};
use crate::secrets::Password;

/// How long to wait for the TCP connection and TLS handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the whole session may take.
const SESSION_TIMEOUT: Duration = Duration::from_secs(600);
/// UIDs per `UID FETCH`.
const FETCH_CHUNK: usize = 50;

/// The `UID SEARCH` criteria: receipts since `since`.
#[must_use]
pub fn search_query(since: NaiveDate) -> String {
    format!(
        "SINCE {} FROM \"{RECEIPT_SENDER}\" SUBJECT \"{RECEIPT_SUBJECT}\"",
        since.format("%-d-%b-%Y")
    )
}

/// Every receipt in `account`'s mailbox since `since`.
///
/// # Errors
/// Connecting, TLS, login, or any IMAP command failed, or it timed out.
pub async fn fetch(
    account: &Account,
    password: &Password,
    since: NaiveDate,
) -> Result<Vec<RawMessage>> {
    tokio::time::timeout(SESSION_TIMEOUT, fetch_inner(account, password, since))
        .await
        .map_err(|_| Error::Imap(format!("{}: timed out", account.host)))?
}

async fn fetch_inner(
    account: &Account,
    password: &Password,
    since: NaiveDate,
) -> Result<Vec<RawMessage>> {
    let connector = TlsConnector::from(Arc::new(client_config(account.tls_cert.as_deref())?));
    let server_name = ServerName::try_from(account.host.clone())
        .map_err(|e| Error::Tls(format!("{}: {e}", account.host)))?;
    let tcp = with_timeout(
        "connect",
        TcpStream::connect((account.host.as_str(), account.port)),
    )
    .await?;
    let handshake =
        |tcp| with_timeout("TLS handshake", connector.connect(server_name.clone(), tcp));
    match account.security {
        Security::Tls => {
            let mut client = Client::new(handshake(tcp).await?);
            greeting(&mut client).await?;
            session(client, account, password, since).await
        }
        Security::Starttls => {
            let mut client = Client::new(tcp);
            greeting(&mut client).await?;
            client.run_command_and_check_ok("STARTTLS", None).await?;
            let client = Client::new(handshake(client.into_inner()).await?);
            session(client, account, password, since).await
        }
    }
}

async fn with_timeout<T>(
    what: &str,
    future: impl Future<Output = std::io::Result<T>>,
) -> Result<T> {
    tokio::time::timeout(CONNECT_TIMEOUT, future)
        .await
        .map_err(|_| Error::Imap(format!("{what}: timed out")))?
        .map_err(|e| Error::Imap(format!("{what}: {e}")))
}

async fn greeting<T>(client: &mut Client<T>) -> Result<()>
where
    T: AsyncRead + AsyncWrite + Unpin + Debug + Send,
{
    client
        .read_response()
        .await
        .map_err(|e| Error::Imap(format!("greeting: {e}")))?
        .map(|_| ())
        .ok_or_else(|| Error::Imap("the server closed the connection before greeting".to_string()))
}

async fn session<T>(
    client: Client<T>,
    account: &Account,
    password: &Password,
    since: NaiveDate,
) -> Result<Vec<RawMessage>>
where
    T: AsyncRead + AsyncWrite + Unpin + Debug + Send,
{
    let mut session = client
        .login(&account.username, password.expose())
        .await
        .map_err(|(e, _)| Error::Imap(format!("login as {} failed: {e}", account.username)))?;
    session
        .examine(&account.mailbox)
        .await
        .map_err(|e| Error::Imap(format!("EXAMINE {:?}: {e}", account.mailbox)))?;
    let mut uids: Vec<u32> = session
        .uid_search(search_query(since))
        .await?
        .into_iter()
        .collect();
    uids.sort_unstable();

    let mut messages = Vec::with_capacity(uids.len());
    for chunk in uids.chunks(FETCH_CHUNK) {
        let set = chunk
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let fetched: Vec<_> = session
            .uid_fetch(set, "BODY.PEEK[]")
            .await?
            .try_collect()
            .await?;
        messages.extend(fetched.iter().filter_map(|fetch| {
            Some(RawMessage {
                origin: format!("{} UID {}", account.name, fetch.uid?),
                bytes: fetch.body()?.to_vec(),
            })
        }));
    }
    // The receipts are in hand; a failed goodbye changes nothing.
    let _ = session.logout().await;
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_names_the_date_sender_and_subject() {
        let since = NaiveDate::from_ymd_opt(2026, 8, 1).expect("date");
        assert_eq!(
            search_query(since),
            "SINCE 1-Aug-2026 FROM \"no_reply@email.apple.com\" SUBJECT \"Your receipt from Apple\""
        );
    }
}
