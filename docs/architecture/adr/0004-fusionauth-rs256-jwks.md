# 0004 Verify FusionAuth access tokens at each API

## Context

FusionAuth issues access tokens that both the gateway and the Rust core consume. Requests can reach either backend directly.

## Decision

Use FusionAuth for OAuth authorization code sign-in with PKCE. The auth front handles the code exchange and refresh cookies. Each API independently verifies RS256 access tokens using cached public keys from FusionAuth's JWKS and checks issuer, audience, expiration, and subject.

## Consequences

Both APIs need matching issuer and audience configuration and access to the JWKS endpoint to load signing keys. Each API enforces its own authentication boundary even when traffic comes through another service. Rotated keys must be published in JWKS.

Sources [auth front sign-in](../../../apps/auth/app/signin/route.ts), [gateway verifier](../../../apps/api/src/auth/access-token.verifier.ts), [core verifier](../../../services/api/src/auth/verifier.rs).
