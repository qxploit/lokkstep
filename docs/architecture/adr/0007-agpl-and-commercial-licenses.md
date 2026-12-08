# 0007 Publish under AGPL-3.0 and offer commercial licenses

## Context

The repository publishes its source under terms that cover both redistribution and use of modified versions as network services. The copyright holder also offers commercial licenses.

## Decision

Declare `AGPL-3.0-only` in the project manifests and keep the AGPL text in `LICENSE`. The `NOTICE` identifies Lokkstep, Inc. as the source of separate commercial licenses.

## Consequences

The `NOTICE` explains that operators of a modified network service must offer complete corresponding source to its users under the AGPL. The terms for commercial use under a separate license come from Lokkstep, Inc. CI checks Rust dependency licenses with cargo-deny.

Sources [License](../../../LICENSE), [Notice](../../../NOTICE), [Cargo workspace](../../../Cargo.toml), [CI](../../../.github/workflows/ci.yml).
