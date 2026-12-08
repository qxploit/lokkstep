//! Logging and tracing setup.
//!
//! Always installs a human-readable log layer filtered by `RUST_LOG`. When
//! `OTEL_EXPORTER_OTLP_ENDPOINT` is set, it also exports every `tracing` span
//! to that OpenTelemetry collector over OTLP/HTTP (protobuf), so requests can
//! be followed in Jaeger, Tempo, Grafana, etc. Without it, nothing is exported.

use anyhow::Context;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::{Resource, trace::SdkTracerProvider};
use tracing_subscriber::{
    EnvFilter, Layer, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};

use crate::config::Config;

/// Service name reported to the collector (`service.name` resource attribute).
pub const SERVICE_NAME: &str = "lokkstep-api";

/// Keeps the exporter alive; dropping it flushes the spans still buffered.
/// Hold it in `main` until the server has stopped.
#[must_use = "dropping the guard stops trace export immediately"]
pub struct TelemetryGuard {
    tracer_provider: Option<SdkTracerProvider>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.tracer_provider.take()
            && let Err(err) = provider.shutdown()
        {
            eprintln!("failed to flush OpenTelemetry spans: {err}");
        }
    }
}

/// Installs the global `tracing` subscriber.
///
/// Call it before starting the Tokio runtime: the OTLP exporter uses a
/// blocking HTTP client that must not be created inside an async context.
pub fn init(config: &Config) -> anyhow::Result<TelemetryGuard> {
    let filter = EnvFilter::try_new(&config.log_filter).with_context(|| {
        format!(
            "RUST_LOG is not a valid log filter: {:?}",
            config.log_filter
        )
    })?;

    let tracer_provider = config
        .otlp_endpoint
        .as_deref()
        .map(build_tracer_provider)
        .transpose()?;

    // The OpenTelemetry layer skips events from the HTTP stack it uses itself;
    // otherwise exporting a span would create new spans, forever.
    let otel_layer = tracer_provider.as_ref().map(|provider| {
        tracing_opentelemetry::layer()
            .with_tracer(provider.tracer(SERVICE_NAME))
            .with_filter(filter_fn(|meta| {
                let target = meta.target();
                !["hyper", "reqwest", "h2", "opentelemetry"]
                    .iter()
                    .any(|noisy| target.starts_with(noisy))
            }))
    });

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(otel_layer)
        .try_init()
        .context("a global tracing subscriber is already installed")?;

    match &config.otlp_endpoint {
        Some(endpoint) => tracing::info!(%endpoint, "exporting traces over OTLP/HTTP"),
        None => tracing::debug!("OTEL_EXPORTER_OTLP_ENDPOINT not set: logs only, no trace export"),
    }
    Ok(TelemetryGuard { tracer_provider })
}

/// Builds a tracer provider that batches spans and sends them to
/// `<endpoint>/v1/traces`, the standard OTLP/HTTP traces path.
fn build_tracer_provider(endpoint: &str) -> anyhow::Result<SdkTracerProvider> {
    let traces_url = format!("{}/v1/traces", endpoint.trim_end_matches('/'));
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_endpoint(traces_url)
        .build()
        .context("could not create the OTLP span exporter")?;
    Ok(SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(Resource::builder().with_service_name(SERVICE_NAME).build())
        .build())
}
