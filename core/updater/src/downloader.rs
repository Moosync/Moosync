use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures::StreamExt;
use reqwest::Client;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::{errors::UpdaterError, models::UpdateInfo, verify::verify_sha256_hex};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(100);

#[tracing::instrument(level = "debug", skip_all)]
fn artifact_filename_from_url(url: &str) -> String {
    let parsed = Url::parse(url).ok();
    let candidate = parsed
        .as_ref()
        .and_then(|value| value.path_segments())
        .and_then(|segments| segments.filter(|segment| !segment.is_empty()).last())
        .unwrap_or("moosync-update.bin");

    let sanitized: String = candidate
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "moosync-update.bin".to_string()
    } else {
        sanitized
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn remove_partial_file(path: &Path) {
    if let Err(err) = fs::remove_file(path)
        && err.kind() != io::ErrorKind::NotFound
    {
        tracing::error!(
            "Failed to remove partial update file '{}': {:?}",
            path.display(),
            err
        );
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn should_emit_progress(
    last_emit: Instant,
    downloaded_bytes: u64,
    last_percent: Option<u64>,
    total_bytes: Option<u64>,
) -> (bool, Option<u64>) {
    let current_percent =
        total_bytes.and_then(|total| (downloaded_bytes.saturating_mul(100)).checked_div(total));
    let percent_advanced = match (current_percent, last_percent) {
        (Some(current), Some(previous)) => current > previous,
        (Some(_), None) => true,
        _ => false,
    };
    let elapsed_enough = last_emit.elapsed() >= PROGRESS_THROTTLE;
    (elapsed_enough || percent_advanced, current_percent)
}

#[tracing::instrument(level = "info", skip_all)]
pub async fn download_verified_artifact<F>(
    client: &Client,
    info: &UpdateInfo,
    dest_root: &Path,
    cancel_flag: &Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PathBuf, UpdaterError>
where
    F: FnMut(u64, Option<u64>),
{
    let version_dir = dest_root.join(&info.version);
    fs::create_dir_all(&version_dir)?;

    let filename = artifact_filename_from_url(&info.download_url);
    let final_path = version_dir.join(&filename);
    let partial_path = version_dir.join(format!("{filename}.part"));
    remove_partial_file(&partial_path);

    let response = client
        .get(&info.download_url)
        .header("User-Agent", format!("Moosync/{}", info.current_version))
        .send()
        .await
        .map_err(|err| {
            tracing::error!(
                "Update download request failed for {}: {:?}",
                info.download_url,
                err
            );
            UpdaterError::Network(err.to_string())
        })?;

    if !response.status().is_success() {
        return Err(UpdaterError::Network(format!(
            "Unexpected HTTP status {} downloading update",
            response.status()
        )));
    }

    let total_bytes = info.size.or_else(|| response.content_length());
    let mut file = tokio::fs::File::create(&partial_path).await?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut downloaded_bytes: u64 = 0;
    let mut last_emit = Instant::now();
    let mut last_percent: Option<u64> = None;

    on_progress(0, total_bytes);

    while let Some(chunk_result) = stream.next().await {
        if cancel_flag.load(Ordering::Relaxed) {
            drop(file);
            remove_partial_file(&partial_path);
            return Err(UpdaterError::Cancelled);
        }

        let chunk = match chunk_result {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::error!("Error streaming update chunk: {:?}", err);
                drop(file);
                remove_partial_file(&partial_path);
                return Err(UpdaterError::Network(err.to_string()));
            }
        };

        if let Err(err) = file.write_all(&chunk).await {
            tracing::error!("Failed writing update chunk to disk: {:?}", err);
            drop(file);
            remove_partial_file(&partial_path);
            return Err(UpdaterError::Io(err));
        }

        hasher.update(&chunk);
        downloaded_bytes = downloaded_bytes.saturating_add(chunk.len() as u64);

        let (emit, current_percent) =
            should_emit_progress(last_emit, downloaded_bytes, last_percent, total_bytes);
        if emit {
            on_progress(downloaded_bytes, total_bytes);
            last_emit = Instant::now();
            last_percent = current_percent;
        }
    }

    if let Err(err) = file.flush().await {
        tracing::error!("Failed flushing update file: {:?}", err);
        drop(file);
        remove_partial_file(&partial_path);
        return Err(UpdaterError::Io(err));
    }
    drop(file);

    on_progress(downloaded_bytes, total_bytes);

    if let Some(expected_size) = info.size
        && downloaded_bytes != expected_size
    {
        remove_partial_file(&partial_path);
        return Err(UpdaterError::SizeMismatch {
            expected: expected_size,
            actual: downloaded_bytes,
        });
    }

    let actual_sha256 = hex::encode(hasher.finalize());
    if let Err(err) = verify_sha256_hex(&actual_sha256, &info.sha256) {
        remove_partial_file(&partial_path);
        return Err(err);
    }

    fs::rename(&partial_path, &final_path)?;
    Ok(final_path)
}
