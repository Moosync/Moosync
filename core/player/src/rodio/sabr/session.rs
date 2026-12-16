use std::collections::{BTreeMap, BTreeSet, HashMap};

use prost::Message;
use sabr::{
    proto::{
        BufferedRange, ClientAbrState, ClientInfo, FormatId, FormatInitializationMetadata,
        MediaHeader, NextRequestPolicy, SabrContext, SabrContextSendingPolicy, SabrContextUpdate,
        SabrError as ProtoSabrError, SabrRedirect, StreamProtectionStatus, StreamerContext,
        TimeRange, VideoPlaybackAbrRequest,
    },
    ump::{Part, PartType},
};
use tracing::debug;

use super::{SabrError, config::SabrConfig};

const FIRST_SEGMENT: i32 = 1;
const ENABLED_AUDIO_ONLY: i32 = 1;
const DEFAULT_BANDWIDTH_ESTIMATE: i64 = 5_000_000;
const ATTESTATION_REJECTED: i32 = 3;

/// Events emitted while feeding UMP parts into [`AudioSabrSession`].
#[derive(Debug, PartialEq, Eq)]
pub enum SabrEvent<'a> {
    Data(&'a [u8]),
    SegmentEnd,
    Redirect(String),
    Reload,
    Rejected,
    Failed {
        kind: Option<String>,
        code: Option<i32>,
    },
    EndOfTrack,
}

#[derive(Clone, Copy, Debug)]
struct ArrivingSegment {
    segment: Option<i32>,
    start_ms: i64,
    end_ms: i64,
    start_ticks: i64,
    end_ticks: i64,
    timescale: Option<i32>,
}

/// Sans-IO state machine for fetching a single audio format over YouTube SABR.
///
/// # Example
/// ```ignore
/// let mut session = AudioSabrSession::new_at(&config, 0);
/// while !session.is_finished() {
///     let body = session.request_body();
///     // POST `body` to `serverAbrStreamingUrl`, parse UMP parts, and feed each:
///     // match session.handle(&part)? { ... }
///     session.abandon_arriving();
/// }
/// ```
pub struct AudioSabrSession {
    format: FormatId,
    ustreamer_config: Vec<u8>,
    client_info: Option<ClientInfo>,
    po_token: Option<Vec<u8>>,
    initialized: bool,
    first_segment: i32,
    stored_segment: i32,
    next_segment: i32,
    stored_start_ms: i64,
    stored_end_ms: i64,
    stored_start_ticks: i64,
    stored_end_ticks: i64,
    stored_timescale: Option<i32>,
    end_segment: Option<i64>,
    end_ms: Option<i64>,
    eof: bool,
    arriving: HashMap<u32, ArrivingSegment>,
    playback_cookie: Option<Vec<u8>>,
    sabr_contexts: BTreeMap<i32, SabrContextUpdate>,
    active_contexts: BTreeSet<i32>,
    backoff_ms: u32,
}

impl AudioSabrSession {
    /// Creates a new audio-only SABR session starting at `start_ms`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_at(config: &SabrConfig, start_ms: i64) -> Self {
        let clamped_start = start_ms.max(0);
        Self {
            format: config.format_id.clone(),
            ustreamer_config: config.ustreamer_config.clone(),
            client_info: config.client_info(),
            po_token: config.po_token.clone(),
            initialized: false,
            first_segment: FIRST_SEGMENT,
            stored_segment: 0,
            next_segment: FIRST_SEGMENT,
            stored_start_ms: clamped_start,
            stored_end_ms: clamped_start,
            stored_start_ticks: 0,
            stored_end_ticks: 0,
            stored_timescale: None,
            end_segment: None,
            end_ms: config.duration_ms,
            eof: false,
            arriving: HashMap::new(),
            playback_cookie: None,
            sabr_contexts: BTreeMap::new(),
            active_contexts: BTreeSet::new(),
            backoff_ms: 0,
        }
    }

    /// Encodes the next `VideoPlaybackAbrRequest` protobuf body.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn request_body(&self) -> Vec<u8> {
        let initialization_format_ids = if self.initialized && self.end_segment.is_some() {
            vec![self.format.clone()]
        } else {
            Vec::new()
        };

        let buffered_ranges = if self.stored_segment > 0 {
            let duration_ticks = self
                .stored_end_ticks
                .saturating_sub(self.stored_start_ticks);
            let time_range = self.stored_timescale.map(|timescale| TimeRange {
                start_ticks: Some(self.stored_start_ticks),
                duration_ticks: Some(duration_ticks),
                timescale: Some(timescale),
            });
            vec![BufferedRange {
                format_id: self.format.clone(),
                start_time_ms: self.stored_start_ms,
                duration_ms: self.stored_end_ms.saturating_sub(self.stored_start_ms),
                start_segment_index: self.first_segment,
                end_segment_index: self.stored_segment,
                time_range,
            }]
        } else {
            Vec::new()
        };

        let sabr_contexts = self
            .active_contexts
            .iter()
            .filter_map(|kind| self.sabr_contexts.get(kind))
            .map(|update| SabrContext {
                kind: update.kind,
                value: update.value.clone(),
            })
            .collect();

        let unsent_sabr_contexts = self
            .sabr_contexts
            .keys()
            .copied()
            .filter(|kind| !self.active_contexts.contains(kind))
            .collect();

        let request = VideoPlaybackAbrRequest {
            client_abr_state: Some(ClientAbrState {
                player_time_ms: Some(self.stored_end_ms),
                bandwidth_estimate: Some(DEFAULT_BANDWIDTH_ESTIMATE),
                enabled_track_types_bitfield: Some(ENABLED_AUDIO_ONLY),
                ..Default::default()
            }),
            initialization_format_ids,
            buffered_ranges,
            video_playback_ustreamer_config: Some(self.ustreamer_config.clone()),
            selected_audio_format_ids: vec![self.format.clone()],
            selected_video_format_ids: Vec::new(),
            streamer_context: Some(StreamerContext {
                client_info: self.client_info.clone(),
                po_token: self.po_token.clone(),
                playback_cookie: self.playback_cookie.clone(),
                sabr_contexts,
                unsent_sabr_contexts,
            }),
        };

        request.encode_to_vec()
    }

    /// Processes a single UMP [`Part`] and returns any resulting [`SabrEvent`].
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn handle<'a>(&mut self, part: &'a Part) -> Result<Option<SabrEvent<'a>>, SabrError> {
        let payload = part.payload();
        match part.kind() {
            PartType::FORMAT_INITIALIZATION_METADATA => {
                self.handle_format_init(payload)?;
                Ok(None)
            }
            PartType::MEDIA_HEADER => {
                self.handle_media_header(payload)?;
                Ok(None)
            }
            PartType::MEDIA => self.handle_media_data(payload),
            PartType::MEDIA_END => self.handle_media_end(payload),
            PartType::NEXT_REQUEST_POLICY => {
                self.handle_next_request_policy(payload)?;
                Ok(None)
            }
            PartType::SABR_CONTEXT_UPDATE => {
                self.handle_context_update(payload)?;
                Ok(None)
            }
            PartType::SABR_CONTEXT_SENDING_POLICY => {
                self.handle_context_sending_policy(payload)?;
                Ok(None)
            }
            PartType::SABR_REDIRECT => {
                let redirect = SabrRedirect::decode(payload)
                    .map_err(|err| SabrError::Protocol(err.to_string()))?;
                Ok(redirect.url.map(SabrEvent::Redirect))
            }
            PartType::STREAM_PROTECTION_STATUS => {
                let status = StreamProtectionStatus::decode(payload)
                    .map_err(|err| SabrError::Protocol(err.to_string()))?;
                debug!(status = status.status, "SABR stream protection status");
                Ok((status.status == Some(ATTESTATION_REJECTED)).then_some(SabrEvent::Rejected))
            }
            PartType::RELOAD_PLAYER_RESPONSE => {
                debug!("SABR reload player response");
                Ok(Some(SabrEvent::Reload))
            }
            PartType::SABR_ERROR => {
                let error = ProtoSabrError::decode(payload)
                    .map_err(|err| SabrError::Protocol(err.to_string()))?;
                debug!(
                    kind = error.kind.as_deref(),
                    code = error.code,
                    "SABR error part"
                );
                Ok(Some(SabrEvent::Failed {
                    kind: error.kind,
                    code: error.code,
                }))
            }
            PartType::END_OF_TRACK => {
                debug!("SABR end of track part");
                self.eof = true;
                Ok(Some(SabrEvent::EndOfTrack))
            }
            other => {
                debug!(part_type = ?other, len = payload.len(), "SABR unhandled UMP part");
                Ok(None)
            }
        }
    }

    /// Discards any incomplete segment state after an HTTP response ends.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn abandon_arriving(&mut self) {
        self.arriving.clear();
        self.next_segment = self.stored_segment + 1;
    }

    /// Returns `true` once all audio segments or `END_OF_TRACK` have arrived.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_finished(&self) -> bool {
        if self.eof {
            return true;
        }
        if let Some(end_segment) = self.end_segment {
            return i64::from(self.stored_segment) >= end_segment;
        }
        self.end_ms
            .is_some_and(|end| self.stored_segment > 0 && self.stored_end_ms >= end)
    }

    /// Returns the server-requested delay in milliseconds before the next
    /// request.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn backoff_ms(&self) -> u32 { self.backoff_ms }

    /// Returns the last stored segment index (`0` before the first segment).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn stored_segment(&self) -> i32 { self.stored_segment }

    #[tracing::instrument(level = "trace", skip_all)]
    fn matches_format(&self, itag: Option<i32>, lmt: Option<u64>, xtags: Option<&str>) -> bool {
        itag.is_some()
            && self.format.itag == itag
            && (lmt.is_none()
                || self.format.last_modified.is_none()
                || self.format.last_modified == lmt)
            && (xtags.is_none() || self.format.xtags.as_deref() == xtags)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_format_init(&mut self, payload: &[u8]) -> Result<(), SabrError> {
        let metadata = FormatInitializationMetadata::decode(payload)
            .map_err(|err| SabrError::Protocol(err.to_string()))?;
        let Some(ref format) = metadata.format_id else {
            return Ok(());
        };
        let matched =
            self.matches_format(format.itag, format.last_modified, format.xtags.as_deref());
        debug!(
            itag = format.itag,
            end_segment = metadata.end_segment_num,
            end_ms = metadata.end_time_ms,
            matched,
            "SABR format init"
        );
        if matched {
            self.end_segment = metadata.end_segment_num;
            if metadata.end_time_ms.is_some() {
                self.end_ms = metadata.end_time_ms;
            }
        }
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_media_header(&mut self, payload: &[u8]) -> Result<(), SabrError> {
        let header =
            MediaHeader::decode(payload).map_err(|err| SabrError::Protocol(err.to_string()))?;
        let Some(header_id) = header.header_id else {
            return Ok(());
        };

        let format = header.format_id.as_ref();
        let itag = header.itag.or_else(|| format.and_then(|f| f.itag));
        let lmt = header.lmt.or_else(|| format.and_then(|f| f.last_modified));
        let xtags = header
            .xtags
            .as_deref()
            .or_else(|| format.and_then(|f| f.xtags.as_deref()));

        let matched = self.matches_format(itag, lmt, xtags);
        debug!(
            header_id,
            itag,
            segment = header.segment_num,
            is_init = header.is_initialization_segment,
            start_ms = header.start_ms,
            duration_ms = header.duration_ms,
            time_range = ?header.time_range,
            matched,
            initialized = self.initialized,
            next_segment = self.next_segment,
            "SABR media header"
        );
        if !matched {
            return Ok(());
        }

        if header.is_initialization_segment == Some(true) {
            if self.initialized || !self.arriving.is_empty() {
                return Ok(());
            }
            self.arriving.insert(
                header_id,
                ArrivingSegment {
                    segment: None,
                    start_ms: 0,
                    end_ms: 0,
                    start_ticks: 0,
                    end_ticks: 0,
                    timescale: None,
                },
            );
            return Ok(());
        }

        let Some(segment) = header.segment_num else {
            return Ok(());
        };
        let is_first = self.stored_segment == 0 && self.next_segment == FIRST_SEGMENT;
        if !self.initialized || !(is_first || segment == self.next_segment) {
            return Ok(());
        }
        if is_first {
            self.first_segment = segment;
        }
        self.next_segment = segment + 1;
        let (start_ms, end_ms, start_ticks, end_ticks, timescale) = resolve_header_timing(&header);
        self.arriving.insert(
            header_id,
            ArrivingSegment {
                segment: Some(segment),
                start_ms,
                end_ms,
                start_ticks,
                end_ticks,
                timescale,
            },
        );
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_media_data<'a>(&self, payload: &'a [u8]) -> Result<Option<SabrEvent<'a>>, SabrError> {
        let Some((&header_id, bytes)) = payload.split_first() else {
            return Err(SabrError::Protocol("Empty MEDIA part".to_string()));
        };
        Ok(self
            .arriving
            .get(&u32::from(header_id))
            .map(|_| SabrEvent::Data(bytes)))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_media_end(
        &mut self,
        payload: &[u8],
    ) -> Result<Option<SabrEvent<'static>>, SabrError> {
        let Some(&header_id) = payload.first() else {
            return Err(SabrError::Protocol("Empty MEDIA_END part".to_string()));
        };
        let Some(arriving) = self.arriving.remove(&u32::from(header_id)) else {
            return Ok(None);
        };
        match arriving.segment {
            Some(segment) => {
                if self.stored_segment == 0 {
                    self.stored_start_ms = arriving.start_ms;
                    self.stored_start_ticks = arriving.start_ticks;
                }
                self.stored_segment = segment;
                self.stored_end_ms = arriving.end_ms;
                self.stored_end_ticks = arriving.end_ticks;
                if arriving.timescale.is_some() {
                    self.stored_timescale = arriving.timescale;
                }
            }
            None => {
                self.initialized = true;
            }
        }
        Ok(Some(SabrEvent::SegmentEnd))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_next_request_policy(&mut self, payload: &[u8]) -> Result<(), SabrError> {
        let policy = NextRequestPolicy::decode(payload)
            .map_err(|err| SabrError::Protocol(err.to_string()))?;
        if policy.playback_cookie.is_some() {
            self.playback_cookie = policy.playback_cookie;
        }
        self.backoff_ms = policy
            .backoff_time_ms
            .and_then(|backoff| u32::try_from(backoff).ok())
            .unwrap_or(0);
        debug!(
            backoff_ms = self.backoff_ms,
            target_audio_readahead_ms = policy.target_audio_readahead_ms,
            has_cookie = self.playback_cookie.is_some(),
            "SABR next request policy"
        );
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_context_update(&mut self, payload: &[u8]) -> Result<(), SabrError> {
        let update = SabrContextUpdate::decode(payload)
            .map_err(|err| SabrError::Protocol(err.to_string()))?;
        if let Some(kind) = update.kind {
            if update.send_by_default == Some(true) {
                self.active_contexts.insert(kind);
            }
            self.sabr_contexts.insert(kind, update);
        }
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_context_sending_policy(&mut self, payload: &[u8]) -> Result<(), SabrError> {
        let policy = SabrContextSendingPolicy::decode(payload)
            .map_err(|err| SabrError::Protocol(err.to_string()))?;
        for kind in policy.start_policy {
            self.active_contexts.insert(kind);
        }
        for kind in policy.stop_policy {
            self.active_contexts.remove(&kind);
        }
        for kind in policy.discard_policy {
            self.active_contexts.remove(&kind);
            self.sabr_contexts.remove(&kind);
        }
        Ok(())
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn resolve_header_timing(header: &MediaHeader) -> (i64, i64, i64, i64, Option<i32>) {
    let range_timing = header.time_range.as_ref().and_then(|range| {
        let timescale = range.timescale?;
        if timescale <= 0 {
            return None;
        }
        let start_ticks = range.start_ticks.unwrap_or(0);
        let end_ticks = start_ticks.saturating_add(range.duration_ticks.unwrap_or(0));
        let start_ms = start_ticks.saturating_mul(1000) / i64::from(timescale);
        let end_ms = end_ticks.saturating_mul(1000) / i64::from(timescale);
        Some((start_ms, end_ms, start_ticks, end_ticks, timescale))
    });

    let ms_start = header.start_ms.unwrap_or(0);
    let ms_end = ms_start.saturating_add(header.duration_ms.unwrap_or(0));

    match (
        header.start_ms.is_some() || header.duration_ms.is_some(),
        range_timing,
    ) {
        (true, Some((_, _, start_ticks, end_ticks, timescale))) => {
            (ms_start, ms_end, start_ticks, end_ticks, Some(timescale))
        }
        (true, None) => (ms_start, ms_end, 0, 0, None),
        (false, Some((start_ms, end_ms, start_ticks, end_ticks, timescale))) => {
            (start_ms, end_ms, start_ticks, end_ticks, Some(timescale))
        }
        (false, None) => (0, 0, 0, 0, None),
    }
}
