//! FusionAuth's public signing keys (JWKS), fetched over HTTP and cached.
//!
//! Every access token names its signing key in the `kid` header. The cache
//! maps `kid` to a ready-to-use RSA public key:
//!
//! - keys are reloaded after [`JwksSettings::max_age`] (FusionAuth may rotate);
//! - a token with an unknown `kid` triggers an immediate reload, because a
//!   new key may have just been published, but at most once per
//!   [`JwksSettings::min_refresh_interval`]: otherwise anyone could make the
//!   API hammer FusionAuth by sending tokens with random `kid`s;
//! - concurrent reloads are merged into one request (single flight);
//! - when FusionAuth is unreachable, already cached keys keep working;
//! - the number of keys kept is capped so a hostile JWKS cannot grow memory.

use std::{collections::HashMap, sync::Arc, time::Duration};

use jsonwebtoken::{
    DecodingKey,
    jwk::{AlgorithmParameters, Jwk, PublicKeyUse},
};
use serde::Deserialize;
use tokio::{
    sync::{Mutex, RwLock},
    time::Instant,
};

/// Timing and size limits of the cache.
#[derive(Debug, Clone, Copy)]
pub struct JwksSettings {
    /// Keys older than this are reloaded on the next lookup.
    pub max_age: Duration,
    /// Minimum pause between two reloads caused by unknown `kid`s.
    pub min_refresh_interval: Duration,
    /// Timeout of one HTTP request to the JWKS endpoint.
    pub fetch_timeout: Duration,
    /// Keys kept at most; extra keys in the document are ignored.
    pub max_keys: usize,
}

impl Default for JwksSettings {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(10 * 60),
            min_refresh_interval: Duration::from_secs(30),
            fetch_timeout: Duration::from_secs(5),
            max_keys: 32,
        }
    }
}

/// Where the key set comes from.
#[derive(Clone)]
pub enum KeySource {
    /// FusionAuth's `/.well-known/jwks.json`, fetched with this client.
    Http {
        client: reqwest::Client,
        url: String,
    },
    /// A JWKS document held in memory. Used by tests (a locally generated
    /// key, no network) and handy for offline tools. The document can be
    /// swapped at runtime to simulate a key rotation.
    InMemory(Arc<std::sync::Mutex<serde_json::Value>>),
}

/// Why no key could be found for a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLookupError {
    /// The key set loaded fine but has no usable key with this `kid`:
    /// the token was not signed by our FusionAuth (or the key was revoked).
    UnknownKey,
    /// The key set could not be loaded and no cached key matches. This is a
    /// server-side problem (FusionAuth down or misconfigured), not a bad token.
    Unavailable(String),
}

/// Cached keys plus when they were loaded.
#[derive(Default)]
struct CachedKeys {
    keys: HashMap<String, Arc<DecodingKey>>,
    loaded_at: Option<Instant>,
}

/// Thread-safe JWKS cache. Share it through an `Arc`.
pub struct JwksCache {
    source: KeySource,
    settings: JwksSettings,
    cached: RwLock<CachedKeys>,
    /// Held while one task reloads, so concurrent lookups wait for that
    /// reload instead of starting their own.
    reload_lock: Mutex<()>,
    /// Number of reloads attempted; read by tests and useful in debugging.
    reload_count: std::sync::atomic::AtomicU64,
}

/// Minimal shape of a JWKS document. Keys are parsed one by one later so a
/// single key of an unsupported type does not make the whole set unusable.
#[derive(Deserialize)]
struct JwksDocument {
    #[serde(default)]
    keys: Vec<serde_json::Value>,
}

impl JwksCache {
    pub fn new(source: KeySource, settings: JwksSettings) -> Self {
        Self {
            source,
            settings,
            cached: RwLock::new(CachedKeys::default()),
            reload_lock: Mutex::new(()),
            reload_count: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Cache over FusionAuth's JWKS endpoint, with default limits.
    pub fn from_url(url: impl Into<String>) -> anyhow::Result<Self> {
        crate::tls::install_crypto_provider();
        let settings = JwksSettings::default();
        let client = reqwest::Client::builder()
            .timeout(settings.fetch_timeout)
            .build()?;
        Ok(Self::new(
            KeySource::Http {
                client,
                url: url.into(),
            },
            settings,
        ))
    }

    /// Cache over an in-memory JWKS document.
    pub fn in_memory(document: serde_json::Value, settings: JwksSettings) -> Self {
        Self::new(
            KeySource::InMemory(Arc::new(std::sync::Mutex::new(document))),
            settings,
        )
    }

    /// How many times the key set was (re)loaded.
    pub fn reload_count(&self) -> u64 {
        self.reload_count.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Returns the public key named `kid`, reloading the set when needed.
    pub async fn key(&self, kid: &str) -> Result<Arc<DecodingKey>, KeyLookupError> {
        // Fast path: a fresh cache that knows the key.
        let (cached_key, loaded_at) = {
            let cached = self.cached.read().await;
            (cached.keys.get(kid).cloned(), cached.loaded_at)
        };
        let is_fresh = loaded_at.is_some_and(|at| at.elapsed() < self.settings.max_age);
        if let (Some(key), true) = (&cached_key, is_fresh) {
            return Ok(key.clone());
        }

        // Unknown kid on a fresh cache: reload only if the last load is old
        // enough, which bounds how often an attacker can force a fetch.
        let may_reload = match (cached_key.is_some(), loaded_at) {
            (_, None) => true,
            (true, Some(_)) => true, // known key, stale cache: periodic refresh
            (false, Some(at)) => at.elapsed() >= self.settings.min_refresh_interval,
        };
        if may_reload {
            let reload_result = self.reload_if_unchanged(loaded_at).await;
            if let Some(key) = self.cached.read().await.keys.get(kid).cloned() {
                if let Err(error) = &reload_result {
                    // Stale but known key: keep serving rather than locking
                    // everyone out while FusionAuth is briefly down.
                    tracing::warn!(%error, "could not refresh FusionAuth keys, using cached keys");
                }
                return Ok(key);
            }
            reload_result.map_err(KeyLookupError::Unavailable)?;
        }
        Err(KeyLookupError::UnknownKey)
    }

    /// Reloads the key set unless another task already did since
    /// `seen_loaded_at` was read (single flight).
    async fn reload_if_unchanged(&self, seen_loaded_at: Option<Instant>) -> Result<(), String> {
        let _reloading = self.reload_lock.lock().await;
        if self.cached.read().await.loaded_at != seen_loaded_at {
            return Ok(()); // someone reloaded while we waited for the lock
        }
        self.reload_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let fetched = self.fetch().await;
        let mut cached = self.cached.write().await;
        // Record the attempt even when it failed, so a dead FusionAuth is
        // not retried on every request (the min interval applies).
        cached.loaded_at = Some(Instant::now());
        let keys = fetched?;
        tracing::debug!(count = keys.len(), "loaded FusionAuth signing keys");
        cached.keys = keys;
        Ok(())
    }

    /// Downloads (or reads) the document and keeps the usable RSA keys.
    async fn fetch(&self) -> Result<HashMap<String, Arc<DecodingKey>>, String> {
        let document: JwksDocument = match &self.source {
            KeySource::Http { client, url } => {
                let response = client
                    .get(url)
                    .send()
                    .await
                    .map_err(|e| format!("JWKS request to {url} failed: {e}"))?;
                if !response.status().is_success() {
                    return Err(format!(
                        "JWKS endpoint {url} answered {}",
                        response.status()
                    ));
                }
                response
                    .json()
                    .await
                    .map_err(|e| format!("JWKS from {url} is not valid JSON: {e}"))?
            }
            KeySource::InMemory(document) => {
                let document = document.lock().map_err(|_| "JWKS lock poisoned")?.clone();
                serde_json::from_value(document).map_err(|e| format!("invalid JWKS: {e}"))?
            }
        };

        let mut keys = HashMap::new();
        for raw_key in document.keys {
            if keys.len() >= self.settings.max_keys {
                tracing::warn!(
                    max = self.settings.max_keys,
                    "JWKS has too many keys, ignoring the rest"
                );
                break;
            }
            // Skip keys we cannot use instead of failing the whole set.
            let Ok(jwk) = serde_json::from_value::<Jwk>(raw_key) else {
                continue;
            };
            if let Some((kid, key)) = usable_signing_key(&jwk) {
                keys.insert(kid, Arc::new(key));
            }
        }
        Ok(keys)
    }
}

/// Keeps RSA keys meant for signatures that carry a `kid`.
fn usable_signing_key(jwk: &Jwk) -> Option<(String, DecodingKey)> {
    let kid = jwk.common.key_id.clone()?;
    if matches!(jwk.common.public_key_use, Some(PublicKeyUse::Encryption)) {
        return None;
    }
    if !matches!(jwk.algorithm, AlgorithmParameters::RSA(_)) {
        return None;
    }
    DecodingKey::from_jwk(jwk).ok().map(|key| (kid, key))
}
