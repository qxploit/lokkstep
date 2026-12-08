# 0005 Share the SolidJS app with a Tauri shell

## Context

The product UI can run in a browser during development and needs a native desktop host. The Tauri crate also anticipates mobile targets.

## Decision

Build the product UI with SolidJS and Vite. Use Tauri 2 to load the Vite dev server during development and bundle the built frontend for desktop. Keep the shell in the same Cargo workspace as the core.

## Consequences

Browser and desktop development share the frontend. Native builds require platform-specific tooling and assets. Mobile support is reflected in the crate and configuration, but the checkout does not establish a released mobile build.

Sources [frontend manifest](../../../apps/app/package.json), [Tauri manifest](../../../apps/app/tauri/src-tauri/Cargo.toml), [Tauri config](../../../apps/app/tauri/src-tauri/tauri.conf.json).
