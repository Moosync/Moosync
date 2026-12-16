use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures_util::StreamExt;
use reqwest::{
    Client,
    header::{ACCEPT, CONTENT_TYPE, USER_AGENT},
};
use sabr::ump::UmpReader;
use tokio::sync::Notify;
use tracing::{debug, info};
use url::Url;

use super::{
    SabrError,
    config::SabrConfig,
    session::{AudioSabrSession, SabrEvent},
};

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";
const MAX_SABR_REQUESTS: u32 = 1000;
const MAX_SABR_STALLED: u32 = 3;
const MAX_SABR_BACKOFF_RETRIES: u32 = 4;
const MAX_BACKOFF_MS: u64 = 10_000;

/// Destination for completed SABR audio segments and backpressure checks.
///
/// # Example
/// ```ignore
/// impl SabrSegmentSink for MySink {
///     fn on_segment<'a>(
///         &'a mut self,
///         bytes: Vec<u8>,
///     ) -> Pin<Box<dyn Future<Output = Result<(), SabrError>> + Send + 'a>> {
///         Box::pin(async move {
///             self.buffer.extend_from_slice(&bytes);
///             Ok(())
///         })
///     }
///     // ...
/// }
/// ```
pub trait SabrSegmentSink: Send {
    fn on_segment<'a>(
        &'a mut self,
        bytes: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<(), SabrError>> + Send + 'a>>;

    fn wait_if_paused<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

/// Cancellation handle shared between a SABR consumer and
/// [`stream_sabr_audio`].
pub struct SabrCancelToken {
    cancelled: AtomicBool,
    notify: Notify,
}

impl Default for SabrCancelToken {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl SabrCancelToken {
    /// Creates an active cancellation token.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    /// Signals cancellation and wakes any awaiting HTTP or backoff tasks.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    /// Returns `true` if [`cancel`](Self::cancel) has been called.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }

    /// Completes once [`cancel`](Self::cancel) is triggered.
    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        self.notify.notified().await;
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn set_request_number(url: &mut Url, request_number: u32) {
    let preserved: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "rn")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(preserved)
        .append_pair("rn", &request_number.to_string());
}

struct RoundTripOutcome {
    redirect_url: Option<Url>,
    end_of_track: bool,
}

#[tracing::instrument(level = "debug", skip_all)]
async fn execute_sabr_round_trip(
    client: &Client,
    url: &Url,
    session: &mut AudioSabrSession,
    sink: &mut dyn SabrSegmentSink,
    cancel: &Arc<SabrCancelToken>,
) -> Result<RoundTripOutcome, SabrError> {
    let response = tokio::select! {
        res = client
            .post(url.clone())
            .header(USER_AGENT, DEFAULT_USER_AGENT)
            .header(CONTENT_TYPE, "application/x-protobuf")
            .header(ACCEPT, "application/vnd.yt-ump")
            .body(session.request_body())
            .send() => {
                res.map_err(|err| SabrError::Http(err.to_string()))?
            }
        _ = cancel.cancelled() => {
            return Ok(RoundTripOutcome {
                redirect_url: None,
                end_of_track: true,
            });
        }
    };

    if !response.status().is_success() {
        return Err(SabrError::Http(format!(
            "HTTP status {}",
            response.status()
        )));
    }

    let mut stream = response.bytes_stream();
    let mut ump_reader = UmpReader::new();
    let mut pending_segment = Vec::new();
    let mut redirect_url: Option<Url> = None;
    let mut end_of_track = false;

    loop {
        let next_chunk = tokio::select! {
            chunk = stream.next() => chunk,
            _ = cancel.cancelled() => return Ok(RoundTripOutcome { redirect_url: None, end_of_track: true }),
        };

        let Some(chunk_result) = next_chunk else {
            break;
        };
        let chunk = chunk_result.map_err(|err| SabrError::Http(err.to_string()))?;
        ump_reader.push(&chunk);

        while let Some(part) = ump_reader
            .next_part()
            .map_err(|err| SabrError::Protocol(err.to_string()))?
        {
            match session.handle(&part)? {
                Some(SabrEvent::Data(bytes)) => pending_segment.extend_from_slice(bytes),
                Some(SabrEvent::SegmentEnd) => {
                    let completed = std::mem::take(&mut pending_segment);
                    if !completed.is_empty() {
                        sink.on_segment(completed).await?;
                    }
                }
                Some(SabrEvent::Redirect(target)) => {
                    let parsed = Url::parse(&target)
                        .map_err(|err| SabrError::InvalidUrl(err.to_string()))?;
                    redirect_url = Some(parsed);
                }
                Some(SabrEvent::Reload) => return Err(SabrError::ReloadRequired),
                Some(SabrEvent::Rejected) => return Err(SabrError::StreamRejected),
                Some(SabrEvent::Failed { kind, code }) => {
                    return Err(SabrError::ServerError { kind, code });
                }
                Some(SabrEvent::EndOfTrack) => {
                    end_of_track = true;
                }
                None => {}
            }
        }
    }

    session.abandon_arriving();
    Ok(RoundTripOutcome {
        redirect_url,
        end_of_track,
    })
}

/// Streams a complete SABR audio track into `sink` until EOF, cancellation, or
/// error.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn stream_sabr_audio(
    config: &SabrConfig,
    sink: &mut dyn SabrSegmentSink,
    cancel: Arc<SabrCancelToken>,
) -> Result<(), SabrError> {
    stream_sabr_audio_at(config, 0, sink, cancel).await
}

/// Streams a SABR audio track into `sink` starting from `start_ms`.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn stream_sabr_audio_at(
    config: &SabrConfig,
    start_ms: i64,
    sink: &mut dyn SabrSegmentSink,
    cancel: Arc<SabrCancelToken>,
) -> Result<(), SabrError> {
    let client = Client::new();
    let mut session = AudioSabrSession::new_at(config, start_ms);
    let mut current_url = config.streaming_url.clone();
    let mut stalled_count = 0u32;
    let mut backoff_retries = 0u32;

    for request_number in 1..=MAX_SABR_REQUESTS {
        if cancel.is_cancelled() || session.is_finished() {
            return Ok(());
        }

        let should_continue = tokio::select! {
            keep_going = sink.wait_if_paused() => keep_going,
            _ = cancel.cancelled() => false,
        };
        if !should_continue || cancel.is_cancelled() {
            return Ok(());
        }

        let before_segment = session.stored_segment();
        set_request_number(&mut current_url, request_number);
        let outcome =
            execute_sabr_round_trip(&client, &current_url, &mut session, sink, &cancel).await?;

        let redirected = if let Some(next_url) = outcome.redirect_url {
            debug!("SABR redirected to {}", next_url);
            current_url = next_url;
            true
        } else {
            false
        };

        if outcome.end_of_track || session.is_finished() {
            info!(
                itag = config.format_id.itag,
                segments = session.stored_segment(),
                "SABR audio stream finished"
            );
            return Ok(());
        }

        let after_segment = session.stored_segment();
        if before_segment == 0 && after_segment > 0 {
            info!(
                itag = config.format_id.itag,
                segments = after_segment,
                "SABR first audio segments received"
            );
        }
        let backoff_ms = u64::from(session.backoff_ms()).min(MAX_BACKOFF_MS);
        debug!(
            request_number,
            before_segment,
            after_segment,
            redirected,
            stalled_count,
            backoff_retries,
            backoff_ms,
            "Completed SABR round trip"
        );

        if after_segment > before_segment || redirected {
            stalled_count = 0;
            backoff_retries = 0;
        } else if backoff_ms > 0 {
            backoff_retries += 1;
            let max_retries = if after_segment == 0 {
                2
            } else {
                MAX_SABR_BACKOFF_RETRIES
            };
            if backoff_retries >= max_retries {
                return Err(SabrError::Stalled);
            }
        } else {
            stalled_count += 1;
            if stalled_count >= MAX_SABR_STALLED {
                return Err(SabrError::Stalled);
            }
        }

        if backoff_ms > 0 {
            debug!(backoff_ms, "Sleeping SABR backoff");
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                _ = cancel.cancelled() => return Ok(()),
            }
            debug!(backoff_ms, "Woke up from SABR backoff");
        }
    }

    Err(SabrError::Stalled)
}
