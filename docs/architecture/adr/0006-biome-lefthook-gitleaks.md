# 0006 Use Biome, Lefthook, and Gitleaks

## Context

Contributors need consistent formatting and early feedback on accidentally staged credentials across development platforms.

## Decision

Use Biome for configured JavaScript, TypeScript, JSON, and CSS checks. Use Lefthook to run Biome and rustfmt on applicable staged files and re-stage fixes. Run Gitleaks against staged changes in the hook and against Git history in CI.

## Consequences

Local hooks need Gitleaks on PATH. CI runs its own Biome, Rust, and secret checks. Biome's top-level include list currently covers `apps/**`, `packages/**`, and root JSON, with exclusions for generated and build files.

Sources [Biome config](../../../biome.jsonc), [Lefthook config](../../../lefthook.yml), [CI](../../../.github/workflows/ci.yml).
