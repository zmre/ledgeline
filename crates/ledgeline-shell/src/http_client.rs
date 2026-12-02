//! Building the outbound `reqwest` clients (Ledgeline's price feeds, bank
//! sync and assistant; both apps' update check) so they work where the OS has
//! no certificate store. The `http-client` feature.
//!
//! reqwest 0.13 trusts the OS store first (its platform verifier, so a
//! corporate TLS-inspecting proxy's root works). Where there is no store to
//! load — a minimal Linux install, the nix build sandbox — that build FAILS.
//! `Client::new()`/`Client::default()` would then panic, so callers never use
//! them: they fall back to the bundled Mozilla roots that reqwest 0.12 always
//! used.

/// Build the client `builder` describes, trusting the OS store, else the
/// bundled roots. `builder` is called again for the fallback (a
/// `ClientBuilder` is spent by `build`), so it must describe the same client
/// both times.
///
/// # Errors
/// The fallback's own build error, when neither builds.
pub fn build(
    builder: impl Fn() -> reqwest::ClientBuilder,
) -> Result<reqwest::Client, reqwest::Error> {
    or_bundled_roots(builder().build(), builder)
}

/// `first`, or when it failed, `builder` trusting only the bundled roots.
/// Apart from [`build`] so a test can hand it a failed first attempt.
fn or_bundled_roots(
    first: Result<reqwest::Client, reqwest::Error>,
    builder: impl Fn() -> reqwest::ClientBuilder,
) -> Result<reqwest::Client, reqwest::Error> {
    first.or_else(|_| builder().tls_certs_only(bundled_roots()).build())
}

/// Mozilla's root set, as compiled into `webpki-root-certs`.
#[must_use]
pub fn bundled_roots() -> Vec<reqwest::Certificate> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A first attempt that failed the way a store-less machine's does: a
    /// builder error from `build()`. (An invalid header stands in for the
    /// missing store; both surface as `reqwest::Error` of kind Builder.)
    fn failed_build() -> Result<reqwest::Client, reqwest::Error> {
        reqwest::Client::builder().user_agent("bad\nagent").build()
    }

    /// The fallback has to build on its own: it is what runs where the OS
    /// store cannot be loaded, and there the only alternative is a panic.
    #[test]
    fn the_bundled_roots_build_a_client_without_the_os_store() {
        let roots = bundled_roots();
        assert!(roots.len() > 100, "Mozilla's set, not a stub");
        reqwest::Client::builder()
            .tls_certs_only(roots)
            .build()
            .expect("a client from the bundled roots alone");
    }

    #[test]
    fn a_failed_first_build_falls_back_to_the_bundled_roots() {
        let first = failed_build();
        assert!(first.as_ref().is_err_and(reqwest::Error::is_builder));
        let client = or_bundled_roots(first, || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
        });
        assert!(client.is_ok(), "the fallback built: {client:?}");
    }

    /// When the fallback fails too, the error comes back — no panic.
    #[test]
    fn a_failed_fallback_is_an_error_not_a_panic() {
        let result = or_bundled_roots(failed_build(), || {
            reqwest::Client::builder().user_agent("bad\nagent")
        });
        assert!(result.is_err_and(|error| error.is_builder()));
    }

    #[test]
    fn a_working_first_build_is_kept() {
        let first = reqwest::Client::builder()
            .tls_certs_only(bundled_roots())
            .build();
        assert!(first.is_ok());
        // The fallback would fail, so an `Ok` proves it never ran.
        let result = or_bundled_roots(first, || {
            reqwest::Client::builder().user_agent("bad\nagent")
        });
        assert!(result.is_ok());
    }
}
