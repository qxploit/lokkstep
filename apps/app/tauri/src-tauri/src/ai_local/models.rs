//! Model files on disk: where they live, which are installed, downloading
//! with resume and SHA-256 verification, and deleting.
//!
//! Layout inside the models directory (`<app data dir>/models`):
//! - `<file>.gguf.part`: download in progress (kept between app runs so a
//!   later download resumes where it stopped);
//! - `<file>.gguf`: complete and verified. A file only gets its final name
//!   after its SHA-256 matched the catalog, so "final name exists" means
//!   "verified" and listing never has to re-hash gigabytes.
//!
//! Nothing here runs on its own: a download only starts from an explicit
//! `ai_local_download_model` call.

use super::catalog::CatalogModel;
use super::error::{AiLocalError, AiResult};
use futures_util::StreamExt;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

/// Where model files are stored.
#[derive(Debug, Clone)]
pub struct ModelStore {
    dir: PathBuf,
}

/// Install state of one catalog model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    /// Complete and verified.
    pub installed: bool,
    /// Bytes on disk (complete file, or the partial download).
    pub downloaded_bytes: u64,
}

/// Download progress, emitted as `ai-local://download-progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub model_id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    /// "downloading", "verifying" or "done".
    pub phase: &'static str,
}

impl ModelStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Final path of a verified model file.
    pub fn model_path(&self, model: &CatalogModel) -> PathBuf {
        self.dir.join(&model.file)
    }

    /// Path of the in-progress download.
    pub fn partial_path(&self, model: &CatalogModel) -> PathBuf {
        self.dir.join(format!("{}.part", model.file))
    }

    pub fn install_state(&self, model: &CatalogModel) -> InstallState {
        let size = |path: PathBuf| std::fs::metadata(path).map(|m| m.len()).ok();
        match size(self.model_path(model)) {
            // Same size as the catalog: verified when it was renamed.
            Some(bytes) if bytes == model.size_bytes => InstallState {
                installed: true,
                downloaded_bytes: bytes,
            },
            _ => InstallState {
                installed: false,
                downloaded_bytes: size(self.partial_path(model)).unwrap_or(0),
            },
        }
    }

    /// Removes the model file and any partial download. Returns whether
    /// anything was deleted.
    pub fn delete(&self, model: &CatalogModel) -> AiResult<bool> {
        let mut deleted = false;
        for path in [self.model_path(model), self.partial_path(model)] {
            match std::fs::remove_file(&path) {
                Ok(()) => deleted = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(deleted)
    }
}

/// Lowercase hex SHA-256 of a file, read in 1 MiB chunks.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    hash_file_into(path, &mut hasher)?;
    Ok(hex(&hasher.finalize()))
}

fn hash_file_into(path: &Path, hasher: &mut Sha256) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(total);
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// Where to resume from given the partial file's length. A partial file that
/// is larger than the real file is corrupt: start over.
pub fn resume_offset(partial_len: u64, total_len: u64) -> u64 {
    if partial_len > total_len {
        0
    } else {
        partial_len
    }
}

/// What to do with the server's answer to a (possibly ranged) GET.
#[derive(Debug, PartialEq, Eq)]
pub enum ResponsePlan {
    /// 206: append to the partial file.
    Append,
    /// 200: the server ignored the range; rewrite the file from zero.
    Restart,
    /// 416: nothing left to download (the partial file is already complete).
    AlreadyComplete,
    /// Anything else is an error.
    Fail(u16),
}

pub fn plan_for_status(status: u16, requested_offset: u64) -> ResponsePlan {
    match status {
        206 if requested_offset > 0 => ResponsePlan::Append,
        200 | 206 => ResponsePlan::Restart,
        416 => ResponsePlan::AlreadyComplete,
        other => ResponsePlan::Fail(other),
    }
}

/// Downloads `model` into `store`, resuming a previous partial download,
/// and verifies its SHA-256 before giving it its final name.
///
/// `cancel` is polled between chunks; `on_progress` is called at most every
/// 250 ms while downloading, plus once per phase change.
pub async fn download_model(
    client: &reqwest::Client,
    store: &ModelStore,
    model: &CatalogModel,
    url: &str,
    cancel: Arc<AtomicBool>,
    mut on_progress: impl FnMut(DownloadProgress) + Send,
) -> AiResult<PathBuf> {
    let final_path = store.model_path(model);
    if store.install_state(model).installed {
        return Ok(final_path);
    }
    tokio::fs::create_dir_all(store.dir()).await?;
    let partial_path = store.partial_path(model);
    let partial_len = tokio::fs::metadata(&partial_path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    let mut offset = resume_offset(partial_len, model.size_bytes);

    let progress = |downloaded: u64, phase: &'static str| DownloadProgress {
        model_id: model.id.clone(),
        downloaded_bytes: downloaded,
        total_bytes: model.size_bytes,
        phase,
    };

    if offset < model.size_bytes {
        let mut request = client.get(url);
        if offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let response = request
            .send()
            .await
            .map_err(|e| AiLocalError::Download(e.to_string()))?;
        let plan = plan_for_status(response.status().as_u16(), offset);
        let mut file = match plan {
            ResponsePlan::Append => {
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(&partial_path)
                    .await?
            }
            ResponsePlan::Restart => {
                offset = 0;
                tokio::fs::File::create(&partial_path).await?
            }
            ResponsePlan::AlreadyComplete => {
                // Fall through to verification of what we have.
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(&partial_path)
                    .await?
            }
            ResponsePlan::Fail(status) => {
                return Err(AiLocalError::Download(format!(
                    "server answered HTTP {status} for {}",
                    model.file
                )));
            }
        };

        if plan != ResponsePlan::AlreadyComplete {
            let mut downloaded = offset;
            let mut last_report = Instant::now();
            on_progress(progress(downloaded, "downloading"));
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                if cancel.load(Ordering::Relaxed) {
                    // Keep the partial file: the next call resumes from here.
                    file.flush().await?;
                    return Err(AiLocalError::DownloadCancelled(model.id.clone()));
                }
                let chunk = chunk.map_err(|e| AiLocalError::Download(e.to_string()))?;
                downloaded += chunk.len() as u64;
                if downloaded > model.size_bytes {
                    drop(file);
                    let _ = tokio::fs::remove_file(&partial_path).await;
                    return Err(AiLocalError::Download(format!(
                        "{} is larger than the catalog says ({} bytes)",
                        model.file, model.size_bytes
                    )));
                }
                file.write_all(&chunk).await?;
                if last_report.elapsed() >= Duration::from_millis(250) {
                    on_progress(progress(downloaded, "downloading"));
                    last_report = Instant::now();
                }
            }
            file.flush().await?;
            file.sync_all().await?;
            if downloaded != model.size_bytes {
                return Err(AiLocalError::Download(format!(
                    "connection closed after {downloaded} of {} bytes; call download again to resume",
                    model.size_bytes
                )));
            }
        }
    }

    // Hash the whole file (resumed downloads included) off the async runtime.
    on_progress(progress(model.size_bytes, "verifying"));
    let hash_path = partial_path.clone();
    let actual = tokio::task::spawn_blocking(move || sha256_file(&hash_path))
        .await
        .map_err(|e| AiLocalError::Download(e.to_string()))??;
    if actual != model.sha256 {
        // A corrupt file cannot be resumed into a good one: delete it.
        let _ = tokio::fs::remove_file(&partial_path).await;
        return Err(AiLocalError::ChecksumMismatch {
            model_id: model.id.clone(),
            expected: model.sha256.clone(),
            actual,
        });
    }
    tokio::fs::rename(&partial_path, &final_path).await?;
    on_progress(progress(model.size_bytes, "done"));
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn model_for(content: &[u8]) -> CatalogModel {
        let mut hasher = Sha256::new();
        hasher.update(content);
        CatalogModel {
            id: "test-model".into(),
            name: "Test".into(),
            description: String::new(),
            parameters: "0B".into(),
            quantization: "Q0".into(),
            license: "MIT".into(),
            repo: "test/test".into(),
            revision: "0".repeat(40),
            file: "test.gguf".into(),
            size_bytes: content.len() as u64,
            sha256: hex(&hasher.finalize()),
            min_memory_bytes: content.len() as u64,
            context_length: 2048,
        }
    }

    /// Minimal HTTP/1.1 server that serves `body` and honours `Range: bytes=N-`.
    /// Returns the file URL; the server task ends with the test runtime.
    async fn serve(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    let mut request = vec![0u8; 4096];
                    let n = socket.read(&mut request).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
                    let start = request
                        .lines()
                        .find_map(|l| l.strip_prefix("range: bytes="))
                        .and_then(|r| r.trim().trim_end_matches('-').parse::<usize>().ok());
                    let (status, slice) = match start {
                        Some(s) => ("206 Partial Content", &body[s..]),
                        None => ("200 OK", &body[..]),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(slice).await;
                });
            }
        });
        format!("http://{addr}/test.gguf")
    }

    #[test]
    fn sha256_of_known_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn resume_and_status_planning() {
        assert_eq!(resume_offset(100, 1000), 100);
        assert_eq!(resume_offset(2000, 1000), 0);
        assert_eq!(plan_for_status(206, 100), ResponsePlan::Append);
        assert_eq!(plan_for_status(200, 100), ResponsePlan::Restart);
        assert_eq!(plan_for_status(416, 1000), ResponsePlan::AlreadyComplete);
        assert_eq!(plan_for_status(404, 0), ResponsePlan::Fail(404));
    }

    #[tokio::test]
    async fn downloads_resumes_and_verifies() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let model = model_for(&body);
        let url = serve(body.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path());

        // Simulate an interrupted earlier download: first 50 000 bytes on disk.
        std::fs::write(store.partial_path(&model), &body[..50_000]).unwrap();
        assert_eq!(store.install_state(&model).downloaded_bytes, 50_000);

        crate::ai_local::install_crypto_provider();
        let client = reqwest::Client::new();
        let mut phases = Vec::new();
        let path = download_model(&client, &store, &model, &url, Arc::default(), |p| {
            phases.push(p.phase)
        })
        .await
        .unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(!store.partial_path(&model).exists());
        assert!(store.install_state(&model).installed);
        assert_eq!(phases.last(), Some(&"done"));

        assert!(store.delete(&model).unwrap());
        assert!(!store.install_state(&model).installed);
    }

    #[tokio::test]
    async fn rejects_checksum_mismatch_and_removes_file() {
        let body = vec![7u8; 10_000];
        let mut model = model_for(&body);
        model.sha256 = "0".repeat(64);
        let url = serve(body).await;
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path());
        crate::ai_local::install_crypto_provider();
        let err = download_model(
            &reqwest::Client::new(),
            &store,
            &model,
            &url,
            Arc::default(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "checksum_mismatch");
        assert!(!store.partial_path(&model).exists());
        assert!(!store.model_path(&model).exists());
    }

    #[tokio::test]
    async fn cancellation_keeps_partial_file() {
        let body = vec![1u8; 100_000];
        let model = model_for(&body);
        let url = serve(body).await;
        let dir = tempfile::tempdir().unwrap();
        let store = ModelStore::new(dir.path());
        let cancel = Arc::new(AtomicBool::new(true));
        crate::ai_local::install_crypto_provider();
        let err = download_model(
            &reqwest::Client::new(),
            &store,
            &model,
            &url,
            cancel,
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "download_cancelled");
        assert!(store.partial_path(&model).exists());
    }
}
