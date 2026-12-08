//! Typed configuration of the API, read once from environment variables.
//!
//! Every setting the service needs lives in [`Config`], so the rest of the code
//! never calls `std::env::var` itself. Parsing happens at startup and fails with
//! a message naming the bad variable, instead of crashing later on first use.
//!
//! | Variable                      | Required | Default | Meaning                                   |
//! |-------------------------------|----------|---------|-------------------------------------------|
//! | `PORT`                        | no       | `8080`  | TCP port the HTTP server listens on       |
//! | `DATABASE_URL`                | no       | unset   | Postgres URL; unset = run without a DB    |
//! | `REDIS_URL`                   | no       | unset   | Redis URL; unset = run without Redis      |
//! | `RUST_LOG`                    | no       | `info`* | Log filter (`tracing_subscriber` syntax)  |
//! | `OTEL_EXPORTER_OTLP_ENDPOINT` | no       | unset   | OTLP/HTTP collector base URL, e.g. `http://localhost:4318`; unset = plain logs only |
//! | `FUSIONAUTH_URL`              | no       | `http://localhost:9011` | FusionAuth base URL; its JWKS is read from `<url>/.well-known/jwks.json` |
//! | `FUSIONAUTH_ISSUER`           | no       | `FUSIONAUTH_URL` | Expected `iss` claim of access tokens (exact string) |
//! | `FUSIONAUTH_CLIENT_ID`        | no       | unset   | Expected `aud` claim (the Lokkstep application id); unset = every signed-in operation answers UNAUTHENTICATED |
//! | `CORS_ORIGINS`                | no       | `http://localhost:5173` | Comma-separated browser origins allowed to call the API with cookies |
//!
//! *`info`, with Postgres notices lowered to warnings (see [`DEFAULT_LOG_FILTER`]).
//!
//! An empty value (`DATABASE_URL=`) counts as unset, which is what most
//! `.env` loaders produce for a commented-out secret.

use thiserror::Error;

/// Port used when `PORT` is not set. Matches `.env.example` and the web app's
/// default `VITE_API_URL`.
pub const DEFAULT_PORT: u16 = 8080;

/// Log filter used when `RUST_LOG` is not set. Postgres notices such as
/// "relation already exists, skipping" (printed on every migration run) are
/// only shown as warnings or worse.
pub const DEFAULT_LOG_FILTER: &str = "info,sqlx::postgres::notice=warn";

/// FusionAuth started by docker/docker-compose.yml (profile `auth`). Same
/// default as the NestJS gateway, so both verify tokens against one server.
pub const DEFAULT_FUSIONAUTH_URL: &str = "http://localhost:9011";

/// Origin of the web app's Vite dev server.
pub const DEFAULT_CORS_ORIGINS: &str = "http://localhost:5173";

/// How the API checks FusionAuth access tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthConfig {
    /// FusionAuth base URL without a trailing slash.
    pub fusionauth_url: String,
    /// Expected `iss` claim, compared as an exact string.
    pub issuer: String,
    /// Expected `aud` claim. `None` means authentication is not configured:
    /// rather than accept tokens minted for any FusionAuth application, the
    /// API then refuses every signed-in operation.
    pub client_id: Option<String>,
}

impl AuthConfig {
    /// Where FusionAuth publishes its public signing keys.
    pub fn jwks_url(&self) -> String {
        format!("{}/.well-known/jwks.json", self.fusionauth_url)
    }
}

/// All runtime settings of the API.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// TCP port to listen on (all interfaces).
    pub port: u16,
    /// Postgres connection string. `None` runs the API without a database.
    pub database_url: Option<String>,
    /// Redis connection string. `None` runs the API without Redis.
    pub redis_url: Option<String>,
    /// Log filter, e.g. `info` or `lokkstep_api=debug,tower_http=debug`.
    pub log_filter: String,
    /// Base URL of an OTLP/HTTP collector. Traces are exported only when set.
    pub otlp_endpoint: Option<String>,
    /// Access token verification settings.
    pub auth: AuthConfig,
    /// Browser origins allowed to call the API with credentials (cookies),
    /// e.g. `http://localhost:5173`. Also checked on WebSocket upgrades.
    pub cors_origins: Vec<String>,
}

/// Why the configuration could not be loaded. Each variant names the
/// environment variable at fault so the startup error is actionable.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("PORT must be a number between 1 and 65535, got {value:?}")]
    InvalidPort { value: String },

    #[error(
        "{variable} must start with one of {expected_schemes:?}, got a value starting with {found:?}"
    )]
    InvalidUrlScheme {
        variable: &'static str,
        expected_schemes: &'static [&'static str],
        /// Only the scheme part is kept, so passwords never end up in logs.
        found: String,
    },

    #[error(
        "CORS_ORIGINS entries must look like `https://app.example.com` (scheme, host, optional port; no path, no `*`), got {value:?}"
    )]
    InvalidCorsOrigin { value: String },
}

impl Config {
    /// Reads the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the configuration through `lookup`, which returns the value of a
    /// variable by name. Production passes the real environment; tests pass a
    /// map, so they never mutate the process environment (unsafe in Rust 2024).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        // Treat empty strings like missing variables.
        let read = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let port = match read("PORT") {
            None => DEFAULT_PORT,
            Some(value) => match value.parse::<u16>() {
                Ok(port) if port != 0 => port,
                _ => return Err(ConfigError::InvalidPort { value }),
            },
        };

        let database_url = read("DATABASE_URL")
            .map(|url| require_scheme("DATABASE_URL", url, &["postgres://", "postgresql://"]))
            .transpose()?;
        let redis_url = read("REDIS_URL")
            .map(|url| require_scheme("REDIS_URL", url, &["redis://", "rediss://"]))
            .transpose()?;
        let otlp_endpoint = read("OTEL_EXPORTER_OTLP_ENDPOINT")
            .map(|url| require_scheme("OTEL_EXPORTER_OTLP_ENDPOINT", url, &["http://", "https://"]))
            .transpose()?;
        let log_filter = read("RUST_LOG").unwrap_or_else(|| DEFAULT_LOG_FILTER.to_string());

        let fusionauth_url = require_scheme(
            "FUSIONAUTH_URL",
            read("FUSIONAUTH_URL").unwrap_or_else(|| DEFAULT_FUSIONAUTH_URL.to_string()),
            &["http://", "https://"],
        )?
        .trim_end_matches('/')
        .to_string();
        let auth = AuthConfig {
            issuer: read("FUSIONAUTH_ISSUER").unwrap_or_else(|| fusionauth_url.clone()),
            client_id: read("FUSIONAUTH_CLIENT_ID"),
            fusionauth_url,
        };

        let cors_origins = parse_cors_origins(
            &read("CORS_ORIGINS").unwrap_or_else(|| DEFAULT_CORS_ORIGINS.to_string()),
        )?;

        Ok(Self {
            port,
            database_url,
            redis_url,
            log_filter,
            otlp_endpoint,
            auth,
            cors_origins,
        })
    }
}

/// Returns `url` unchanged when it starts with one of `schemes`, otherwise an
/// error that shows only the scheme the user actually wrote.
fn require_scheme(
    variable: &'static str,
    url: String,
    schemes: &'static [&'static str],
) -> Result<String, ConfigError> {
    if schemes.iter().any(|scheme| url.starts_with(scheme)) {
        Ok(url)
    } else {
        let found = url
            .split_once("://")
            .map_or("<no scheme>", |(scheme, _)| scheme)
            .to_string();
        Err(ConfigError::InvalidUrlScheme {
            variable,
            expected_schemes: schemes,
            found,
        })
    }
}

/// Splits `CORS_ORIGINS` on commas and checks each entry is a bare origin.
/// A wildcard is refused on purpose: browsers never send cookies to `*`, and
/// echoing any origin back with credentials would let every site act as the
/// signed-in user.
fn parse_cors_origins(raw: &str) -> Result<Vec<String>, ConfigError> {
    let mut origins = Vec::new();
    for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let origin = entry.trim_end_matches('/');
        let host_part = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"));
        let is_bare_origin = host_part
            .is_some_and(|host| !host.is_empty() && !host.contains(['/', '*', '?', '#', '@', ' ']));
        if !is_bare_origin {
            return Err(ConfigError::InvalidCorsOrigin {
                value: entry.to_string(),
            });
        }
        origins.push(origin.to_string());
    }
    Ok(origins)
}

/// Hand-written so connection strings (which carry passwords) never appear in
/// logs or panic messages: only "set"/"unset" is shown for them.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let presence = |value: &Option<String>| if value.is_some() { "set" } else { "unset" };
        f.debug_struct("Config")
            .field("port", &self.port)
            .field("database_url", &presence(&self.database_url))
            .field("redis_url", &presence(&self.redis_url))
            .field("log_filter", &self.log_filter)
            .field("otlp_endpoint", &self.otlp_endpoint)
            .field("auth", &self.auth)
            .field("cors_origins", &self.cors_origins)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Builds a config from a fixed list of variables.
    fn config_from(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    #[test]
    fn empty_environment_uses_defaults() {
        let config = config_from(&[]).unwrap();
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.database_url, None);
        assert_eq!(config.redis_url, None);
        assert_eq!(config.log_filter, DEFAULT_LOG_FILTER);
        assert_eq!(config.otlp_endpoint, None);
        assert_eq!(config.auth.fusionauth_url, DEFAULT_FUSIONAUTH_URL);
        assert_eq!(config.auth.issuer, DEFAULT_FUSIONAUTH_URL);
        assert_eq!(config.auth.client_id, None);
        assert_eq!(config.cors_origins, vec![DEFAULT_CORS_ORIGINS.to_string()]);
    }

    #[test]
    fn reads_auth_settings() {
        let config = config_from(&[
            ("FUSIONAUTH_URL", "https://auth.example.com/"),
            ("FUSIONAUTH_CLIENT_ID", "client-1"),
        ])
        .unwrap();
        assert_eq!(config.auth.fusionauth_url, "https://auth.example.com");
        // The issuer defaults to the URL without its trailing slash.
        assert_eq!(config.auth.issuer, "https://auth.example.com");
        assert_eq!(config.auth.client_id.as_deref(), Some("client-1"));
        assert_eq!(
            config.auth.jwks_url(),
            "https://auth.example.com/.well-known/jwks.json"
        );

        let config = config_from(&[("FUSIONAUTH_ISSUER", "https://issuer.example.com")]).unwrap();
        assert_eq!(config.auth.issuer, "https://issuer.example.com");
    }

    #[test]
    fn parses_cors_origins() {
        let config = config_from(&[(
            "CORS_ORIGINS",
            "http://localhost:5173, https://app.lokkstep.com/",
        )])
        .unwrap();
        assert_eq!(
            config.cors_origins,
            vec!["http://localhost:5173", "https://app.lokkstep.com"]
        );
        for bad in [
            "*",
            "localhost:5173",
            "https://app.example.com/path",
            "https://*.example.com",
        ] {
            assert!(
                matches!(
                    config_from(&[("CORS_ORIGINS", bad)]),
                    Err(ConfigError::InvalidCorsOrigin { .. })
                ),
                "CORS_ORIGINS={bad} should be rejected"
            );
        }
    }

    #[test]
    fn reads_every_variable() {
        let config = config_from(&[
            ("PORT", "9000"),
            ("DATABASE_URL", "postgres://u:p@localhost:5432/db"),
            ("REDIS_URL", "redis://localhost:6379"),
            ("RUST_LOG", "debug"),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:4318"),
        ])
        .unwrap();
        assert_eq!(config.port, 9000);
        assert_eq!(
            config.database_url.as_deref(),
            Some("postgres://u:p@localhost:5432/db")
        );
        assert_eq!(config.redis_url.as_deref(), Some("redis://localhost:6379"));
        assert_eq!(config.log_filter, "debug");
        assert_eq!(
            config.otlp_endpoint.as_deref(),
            Some("http://localhost:4318")
        );
    }

    #[test]
    fn empty_values_count_as_unset() {
        let config =
            config_from(&[("DATABASE_URL", ""), ("REDIS_URL", "  "), ("PORT", "")]).unwrap();
        assert_eq!(config.database_url, None);
        assert_eq!(config.redis_url, None);
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn rejects_bad_ports() {
        for bad in ["abc", "0", "70000", "-1"] {
            assert_eq!(
                config_from(&[("PORT", bad)]),
                Err(ConfigError::InvalidPort {
                    value: bad.to_string()
                }),
                "PORT={bad} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_wrong_url_scheme_without_leaking_the_url() {
        let err = config_from(&[("DATABASE_URL", "mysql://root:secret@db/app")]).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("DATABASE_URL"));
        assert!(message.contains("\"mysql\""));
        assert!(!message.contains("secret"), "password leaked: {message}");
    }

    #[test]
    fn debug_output_hides_connection_strings() {
        let config = config_from(&[("DATABASE_URL", "postgres://u:hunter2@localhost/db")]).unwrap();
        let printed = format!("{config:?}");
        assert!(!printed.contains("hunter2"));
        assert!(printed.contains("database_url: \"set\""));
    }
}
