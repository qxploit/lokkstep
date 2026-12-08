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

        Ok(Self {
            port,
            database_url,
            redis_url,
            log_filter,
            otlp_endpoint,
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
