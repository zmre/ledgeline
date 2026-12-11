//! The TLS client config: public CA roots, or one pinned certificate.
//!
//! Proton Mail Bridge serves IMAP on loopback with a self-signed certificate
//! that is also marked as a CA, which ordinary path validation rejects even
//! when it is the only trust anchor. Bridge can export that certificate, so
//! the account names it (`tls_cert`) and the server must present exactly
//! those bytes — a pin, stricter than CA validation (the handshake signature
//! is still checked against the pinned key, so the server must hold it).
//! There is no "accept any certificate" option.

use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

use crate::error::{Error, Result};

/// aws-lc-rs, named explicitly: the workspace enables both of rustls'
/// providers, so there is no single process-wide default to fall back on.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// The first certificate in a PEM file.
///
/// # Errors
/// The file can't be read or holds no certificate.
pub(crate) fn read_pinned(path: &Path) -> Result<CertificateDer<'static>> {
    let tls_error = |msg: String| Error::Tls(format!("{}: {msg}", path.display()));
    CertificateDer::pem_file_iter(path)
        .map_err(|e| tls_error(e.to_string()))?
        .next()
        .ok_or_else(|| tls_error("no certificate in the file".to_string()))?
        .map_err(|e| tls_error(e.to_string()))
}

/// A client config trusting `pinned` only, or the Mozilla roots.
///
/// # Errors
/// The pinned certificate can't be read.
pub(crate) fn client_config(pinned: Option<&Path>) -> Result<ClientConfig> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?;
    Ok(match pinned {
        Some(path) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCert {
                cert: read_pinned(path)?,
                provider,
            }))
            .with_no_client_auth(),
        None => builder
            .with_root_certificates(RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            })
            .with_no_client_auth(),
    })
}

/// Accepts exactly one end-entity certificate, byte for byte.
#[derive(Debug)]
struct PinnedCert {
    cert: CertificateDer<'static>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.cert.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
