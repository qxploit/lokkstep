//! TLS crypto provider for outgoing HTTPS (FusionAuth JWKS, OTLP export).
//!
//! reqwest is built with `rustls-no-provider` so the workspace does not pull
//! aws-lc-rs (a C library) next to `ring`, which sqlx already uses. rustls
//! then needs a process-wide provider installed before the first client is
//! built; [`install_crypto_provider`] does that and is safe to call many times.

/// Installs `ring` as the process default rustls provider (no-op if any
/// provider is already installed).
///
/// rustls 0.23.48 deprecates the ring provider because it lacks post-quantum
/// key exchange (aws-lc-rs has it). Accepted for now: these connections only
/// fetch public keys and export traces, and switching means adding a C
/// build dependency. Revisit when ring gains ML-KEM or before handling
/// long-lived secrets over these clients.
#[allow(deprecated)]
pub fn install_crypto_provider() {
    // `install_default` fails only when a provider is already set: fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
}
