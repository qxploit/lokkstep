//! Writes the GraphQL schema (SDL) to `services/api/schema.graphql`.
//!
//! The web app generates its TypeScript types from that file, so it must match
//! the Rust schema. Run after any GraphQL change:
//!
//! ```text
//! cargo run -p lokkstep-api --bin export-schema           # rewrite the file
//! cargo run -p lokkstep-api --bin export-schema -- --check  # exit 1 if outdated (CI)
//! ```

use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema.graphql");
    let sdl = lokkstep_api::graphql::schema_sdl();
    let check_only = std::env::args().any(|arg| arg == "--check");

    if check_only {
        // Compare ignoring CRLF/LF differences from Windows checkouts.
        let current = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        if current == sdl {
            println!("{} is up to date", path.display());
            ExitCode::SUCCESS
        } else {
            eprintln!(
                "{} is outdated: run `cargo run -p lokkstep-api --bin export-schema`",
                path.display()
            );
            ExitCode::FAILURE
        }
    } else {
        match std::fs::write(&path, &sdl) {
            Ok(()) => {
                println!("wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("could not write {}: {err}", path.display());
                ExitCode::FAILURE
            }
        }
    }
}
