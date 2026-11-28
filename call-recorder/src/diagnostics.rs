use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use whatsapp_rust::{time::Instant, voip_control::MediaStats};

use crate::domain::utc_now;

const EVENT_LIMIT: usize = 128;
const SNAPSHOT_LIMIT: usize = 120;
const LEVEL_WINDOW: Duration = Duration::from_millis(550);

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostics {
    pub events: VecDeque<DiagnosticEvent>,
    pub event_counts: BTreeMap<String, u64>,
    pub snapshots: VecDeque<MediaSnapshot>,
    pub snapshots_dropped: u64,
    #[serde(default)]
    pub media_ready_at: Option<DateTime<Utc>>,
    pub first_authenticated_rtp_observed_at: Option<DateTime<Utc>>,
    pub last_authenticated_rtp_observed_at: Option<DateTime<Utc>>,
    pub capture: Option<CaptureSummary>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticEvent {
    pub at: DateTime<Utc>,
    pub code: String,
    #[serde(skip_serializing_if = "Value::is_null", default)]
    pub detail: Value,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSnapshot {
    pub at: DateTime<Utc>,
    pub counters: BTreeMap<String, u32>,
}

impl Diagnostics {
    pub fn event(&mut self, code: &str, detail: Value) {
        *self.event_counts.entry(code.into()).or_default() += 1;
        if self.events.len() == EVENT_LIMIT {
            self.events.pop_front();
        }
        self.events.push_back(DiagnosticEvent {
            at: utc_now(),
            code: code.into(),
            detail,
        });
    }

    pub fn snapshot(&mut self, stats: MediaStats) {
        let at = utc_now();
        let previous = self
            .snapshots
            .back()
            .and_then(|value| value.counters.get("rtp_received"))
            .copied()
            .unwrap_or(0);
        if stats.rtp_received > 0 && stats.rtp_received != previous {
            self.first_authenticated_rtp_observed_at.get_or_insert(at);
            self.last_authenticated_rtp_observed_at = Some(at);
        }
        if self.snapshots.len() == SNAPSHOT_LIMIT {
            self.snapshots.pop_front();
            self.snapshots_dropped += 1;
        }
        macro_rules! counters {
            ($($field:ident),+ $(,)?) => {
                BTreeMap::from([$((stringify!($field).into(), u32::from(stats.$field))),+])
            };
        }
        self.snapshots.push_back(MediaSnapshot {
            at,
            counters: counters![
                rtp_received,
                rtp_payload_type_unexpected,
                srtp_unprotect_failed,
                sframe_decrypt_failed,
                audio_frames_decoded,
                audio_frames_delivered,
                audio_frames_concealed,
                mlow_off_point_dropped,
                mlow_inactive_or_sid,
                foreign_frames_decoded,
                audio_frames_without_decoder,
                outbound_frames_without_encoder,
                playout_trimmed_samples,
                inbound_pipe_dropped,
                audio_sink_dropped,
                relay_packet_unclassified,
                forwarding_envelope_rejected,
                codec_switches,
                video_rtp_received,
                piggybacked_audio_received,
                auxiliary_rtp_authenticated,
                last_unexpected_payload_type,
            ],
        });
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSummary {
    pub first_pcm_at: Option<DateTime<Utc>>,
    pub first_nonzero_at: Option<DateTime<Utc>>,
    pub last_nonzero_at: Option<DateTime<Utc>>,
    pub first_nonzero_sample: Option<u64>,
    pub last_nonzero_sample: Option<u64>,
    pub buffers: u64,
    pub zero_buffers: u64,
    pub samples: u64,
    pub nonzero_samples: u64,
    pub clipped_samples: u64,
    pub peak: u16,
    pub rms_dbfs: Option<f64>,
    pub pcm_bytes_written: u64,
}

#[derive(Default)]
pub(crate) struct CaptureMeter {
    pub summary: CaptureSummary,
    squares: u64,
    recent_levels: VecDeque<(Instant, u16)>,
}

impl CaptureMeter {
    pub fn observe(&mut self, samples: &[i16]) -> bool {
        let at = utc_now();
        let summary = &mut self.summary;
        summary.first_pcm_at.get_or_insert(at);
        summary.buffers += 1;
        let mut peak = 0;
        let mut first_signal = false;
        for (index, sample) in samples.iter().copied().enumerate() {
            let magnitude = sample.unsigned_abs();
            peak = peak.max(magnitude);
            self.squares += u64::from(magnitude).pow(2);
            if magnitude > 0 {
                if summary.nonzero_samples == 0 {
                    first_signal = true;
                    summary.first_nonzero_at = Some(at);
                    summary.first_nonzero_sample = Some(summary.samples + index as u64);
                }
                summary.nonzero_samples += 1;
                summary.last_nonzero_sample = Some(summary.samples + index as u64);
                summary.last_nonzero_at = Some(at);
                summary.clipped_samples += u64::from(matches!(sample, i16::MIN | i16::MAX));
            }
        }
        summary.samples += samples.len() as u64;
        summary.zero_buffers += u64::from(peak == 0);
        summary.peak = summary.peak.max(peak);
        let now = Instant::now();
        self.recent_levels
            .retain(|(at, _)| now.saturating_duration_since(*at) <= LEVEL_WINDOW);
        self.recent_levels.push_back((now, peak));
        first_signal
    }

    pub fn level(&self) -> Option<f64> {
        let peak = self
            .recent_levels
            .iter()
            .filter(|(at, _)| at.elapsed() <= LEVEL_WINDOW)
            .map(|(_, peak)| *peak)
            .max()?;
        dbfs(f64::from(peak))
    }

    pub fn summary(&self) -> CaptureSummary {
        let mut summary = self.summary.clone();
        if summary.samples > 0 {
            summary.rms_dbfs = dbfs((self.squares as f64 / summary.samples as f64).sqrt());
        }
        summary
    }
}

fn dbfs(amplitude: f64) -> Option<f64> {
    (amplitude > 0.0).then(|| 20.0 * (amplitude / 32768.0).log10())
}
