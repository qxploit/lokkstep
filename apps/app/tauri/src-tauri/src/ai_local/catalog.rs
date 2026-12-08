//! Built-in catalog of recommended GGUF chat models.
//!
//! The list lives in `catalog.json` next to this file and is compiled into the
//! binary. Every entry is pinned to a repository commit (`revision`) so its
//! `sha256` can never silently change under us. Only permissively licensed
//! models (Apache-2.0, MIT) are listed, each with its license.

use serde::{Deserialize, Serialize};

/// The raw catalog compiled into the app.
const CATALOG_JSON: &str = include_str!("catalog.json");

/// Host the model files are downloaded from.
const MODEL_HOST: &str = "https://huggingface.co";

/// One downloadable model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    /// Stable id used by every command (`ai_local_download_model`, ...).
    pub id: String,
    /// Display name.
    pub name: String,
    pub description: String,
    /// Parameter count label, e.g. "1.5B".
    pub parameters: String,
    /// GGUF quantization, e.g. "Q4_K_M".
    pub quantization: String,
    /// SPDX license id of the model weights.
    pub license: String,
    /// Repository on the model host, e.g. "Qwen/Qwen2.5-0.5B-Instruct-GGUF".
    pub repo: String,
    /// Commit of `repo` the file and checksum were taken from.
    pub revision: String,
    /// File name inside the repository (also the name on disk).
    pub file: String,
    /// Exact file size in bytes.
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
    /// Memory (RAM or VRAM) needed to run with a small context.
    pub min_memory_bytes: u64,
    /// Context length the model was trained for.
    pub context_length: u32,
}

impl CatalogModel {
    /// Direct download URL of the file at the pinned revision.
    pub fn download_url(&self) -> String {
        format!(
            "{MODEL_HOST}/{}/resolve/{}/{}",
            self.repo, self.revision, self.file
        )
    }
}

#[derive(Debug, Deserialize)]
struct CatalogFile {
    version: u32,
    models: Vec<CatalogModel>,
}

/// Parses and validates a catalog document.
pub fn parse_catalog(json: &str) -> Result<Vec<CatalogModel>, String> {
    let file: CatalogFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if file.version != 1 {
        return Err(format!("unsupported catalog version {}", file.version));
    }
    let mut seen = std::collections::HashSet::new();
    for model in &file.models {
        if !seen.insert(model.id.as_str()) {
            return Err(format!("duplicate model id `{}`", model.id));
        }
        let is_hex = model.sha256.len() == 64
            && model
                .sha256
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if !is_hex {
            return Err(format!("model `{}` has an invalid sha256", model.id));
        }
        // The file name becomes a path on disk: refuse anything that could
        // leave the models directory.
        if model.file.contains(['/', '\\'])
            || model.file.contains("..")
            || !model.file.ends_with(".gguf")
        {
            return Err(format!("model `{}` has an unsafe file name", model.id));
        }
        if model.size_bytes == 0 || model.min_memory_bytes < model.size_bytes {
            return Err(format!("model `{}` has inconsistent sizes", model.id));
        }
    }
    Ok(file.models)
}

/// The built-in catalog. Panics only if `catalog.json` is broken, which the
/// unit tests catch before release.
pub fn builtin_catalog() -> Vec<CatalogModel> {
    parse_catalog(CATALOG_JSON).expect("built-in catalog.json is valid")
}

/// Looks a model up by id.
pub fn find_model(id: &str) -> Option<CatalogModel> {
    builtin_catalog().into_iter().find(|m| m.id == id)
}

/// How a model fits this machine, shown next to each catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFit {
    /// Runs entirely on the accelerator.
    Gpu,
    /// Runs, at least partly on the CPU (slower).
    Cpu,
    /// Larger than this machine should run.
    TooLarge,
}

/// Classifies `model` against the recommendation's limits.
pub fn classify_fit(
    model: &CatalogModel,
    max_gpu_resident_bytes: u64,
    max_model_bytes: u64,
) -> ModelFit {
    if model.size_bytes <= max_gpu_resident_bytes {
        ModelFit::Gpu
    } else if model.size_bytes <= max_model_bytes {
        ModelFit::Cpu
    } else {
        ModelFit::TooLarge
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_is_valid_and_permissive() {
        let models = builtin_catalog();
        assert!(models.len() >= 5);
        for m in &models {
            assert!(
                matches!(m.license.as_str(), "Apache-2.0" | "MIT"),
                "{} has a non-permissive license {}",
                m.id,
                m.license
            );
            assert_eq!(m.revision.len(), 40, "{} must be pinned to a commit", m.id);
        }
        // At least one model under 1 GB for low-end machines.
        assert!(models.iter().any(|m| m.size_bytes < 1_000_000_000));
    }

    #[test]
    fn builds_pinned_download_url() {
        let m = find_model("qwen2.5-0.5b-instruct-q4_k_m").unwrap();
        assert_eq!(
            m.download_url(),
            "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67/qwen2.5-0.5b-instruct-q4_k_m.gguf"
        );
    }

    fn entry(file: &str, sha: &str) -> String {
        format!(
            r#"{{"version":1,"models":[{{"id":"a","name":"A","description":"","parameters":"1B",
            "quantization":"Q4","license":"MIT","repo":"r/r","revision":"x","file":"{file}",
            "sizeBytes":10,"sha256":"{sha}","minMemoryBytes":20,"contextLength":2048}}]}}"#
        )
    }

    #[test]
    fn rejects_unsafe_file_names_and_bad_hashes() {
        let good_sha = "a".repeat(64);
        assert!(parse_catalog(&entry("ok.gguf", &good_sha)).is_ok());
        assert!(parse_catalog(&entry("../evil.gguf", &good_sha)).is_err());
        assert!(parse_catalog(&entry("dir/x.gguf", &good_sha)).is_err());
        assert!(parse_catalog(&entry("x.exe", &good_sha)).is_err());
        assert!(parse_catalog(&entry("ok.gguf", "ABC")).is_err());
    }

    #[test]
    fn classifies_fit() {
        let m = find_model("qwen3-4b-q4_k_m").unwrap(); // ~2.5 GB
        assert_eq!(
            classify_fit(&m, 3_000_000_000, 8_000_000_000),
            ModelFit::Gpu
        );
        assert_eq!(classify_fit(&m, 0, 8_000_000_000), ModelFit::Cpu);
        assert_eq!(classify_fit(&m, 0, 1_000_000_000), ModelFit::TooLarge);
    }
}
