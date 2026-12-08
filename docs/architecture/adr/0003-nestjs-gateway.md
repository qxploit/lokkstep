# 0003 Use NestJS for the client gateway

## Context

Desktop and mobile clients need account and billing endpoints in addition to the product's GraphQL API. Billing and hosted AI have their own external integrations and storage.

## Decision

Run a separate NestJS HTTP service for session inspection, billing, hosted AI, and health. Probe Rust readiness through `CORE_API_URL`. The current Solid client sends GraphQL operations directly to the Rust core.

## Consequences

The gateway has its own configuration and deployment. Core readiness is reported through the gateway at `GET /health/core`, and each service authenticates its own protected requests. The current gateway exposes no GraphQL proxy.

Sources [gateway modules](../../../apps/api/src/app.module.ts), [core health probe](../../../apps/api/src/health/core-health.service.ts), [client API configuration](../../../apps/app/src/lib/api-config.ts).
