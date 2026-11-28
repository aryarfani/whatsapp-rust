use std::{
    collections::HashMap,
    io::SeekFrom,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::Semaphore,
};
use uuid::Uuid;
use whatsapp_rust::async_channel::Receiver;

use crate::{
    calls::Calls,
    diagnostics::{CaptureMeter, CaptureSummary},
    domain::CallStatus,
};

const HEADER_BYTES: usize = 44;
const WAVEFORM_BINS: u64 = 160;
static WAVEFORM_READS: Semaphore = Semaphore::const_new(2);
pub const SAMPLE_RATE: u32 = 16_000;

#[derive(Clone)]
pub struct Recordings {
    root: PathBuf,
    calls: Calls,
    meters: Arc<Mutex<HashMap<Uuid, CaptureMeter>>>,
}

pub struct PendingWav {
    id: Uuid,
    file: File,
    data_bytes: u32,
}

impl Recordings {
    pub fn new(root: PathBuf, calls: Calls) -> Self {
        Self {
            root,
            calls,
            meters: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn level(&self, id: Uuid) -> Option<f64> {
        self.meters.lock().ok()?.get(&id)?.level()
    }

    pub(crate) fn capture_summary(&self, id: Uuid) -> Option<CaptureSummary> {
        Some(self.meters.lock().ok()?.get(&id)?.summary())
    }

    pub fn path(&self, id: Uuid) -> PathBuf {
        self.root.join(format!("{id}.wav"))
    }

    fn pending_path(&self, id: Uuid) -> PathBuf {
        self.root.join(format!("{id}.wav.part"))
    }

    pub async fn capture(&self, id: Uuid, pcm: Receiver<Vec<i16>>) -> Result<Option<PendingWav>> {
        let mut draft: Option<PendingWav> = None;
        while let Ok(samples) = pcm.recv().await {
            if samples.is_empty() {
                continue;
            }
            let first_signal = self
                .meters
                .lock()
                .map_err(|_| anyhow::anyhow!("capture meter lock poisoned"))?
                .entry(id)
                .or_default()
                .observe(&samples);
            let first = draft.is_none();
            if first {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(self.pending_path(id))
                    .await?;
                file.write_all(&wave_header(0)).await?;
                draft = Some(PendingWav {
                    id,
                    file,
                    data_bytes: 0,
                });
            }
            if let Some(wav) = &mut draft {
                wav.write(&samples).await?;
                if let Ok(mut meters) = self.meters.lock()
                    && let Some(meter) = meters.get_mut(&id)
                {
                    meter.summary.pcm_bytes_written = u64::from(wav.data_bytes);
                }
                if first_signal {
                    wav.file.flush().await?;
                    self.calls.first_audio(id, crate::domain::utc_now()).await?;
                }
            }
        }
        Ok(draft)
    }

    pub async fn complete(
        &self,
        id: Uuid,
        reason: &'static str,
        media_failed: bool,
        capture: Result<Option<PendingWav>>,
    ) -> Result<bool> {
        if !self.calls.saving(id, reason).await? {
            return Ok(false);
        }
        let summary = self
            .meters
            .lock()
            .ok()
            .and_then(|mut meters| meters.remove(&id))
            .unwrap_or_default()
            .summary();
        let has_audio = summary.nonzero_samples > 0;
        let mut write_failure = None;
        let (status, audio_ms, end_reason) = match capture {
            Ok(Some(wav)) if !media_failed && has_audio => match self.publish(id, wav).await {
                Ok(duration) => (CallStatus::Saved, Some(duration), None),
                Err(error) => {
                    write_failure = Some(write_error("publish", &error));
                    (CallStatus::Failed, None, Some("recording_write_failed"))
                }
            },
            Ok(_) if !media_failed => (CallStatus::NoAudio, None, None),
            Ok(_) => (CallStatus::Failed, None, None),
            Err(error) => {
                write_failure = Some(write_error("capture", &error));
                (CallStatus::Failed, None, Some("recording_write_failed"))
            }
        };
        if status != CallStatus::Saved {
            let _ = fs::remove_file(self.pending_path(id)).await;
        }
        let nonzero_samples = summary.nonzero_samples;
        let samples = summary.samples;
        if self
            .calls
            .update_diagnostics(id, move |report| {
                report.capture = Some(summary);
                if let Some(detail) = write_failure {
                    report.event("recording_io_failure", detail);
                }
                report.event(
                    "recording_finalized",
                    serde_json::json!({
                        "status": status,
                        "wavDurationMs": audio_ms,
                        "reason": end_reason.unwrap_or(reason)
                    }),
                );
            })
            .await
            .is_err()
        {
            eprintln!("Call Recorder could not persist capture diagnostics for {id}");
        }
        let finished = self.calls.finish(id, status, audio_ms, end_reason).await?;
        if finished {
            println!(
                "Call Recorder {id}: {status:?} ({}), {nonzero_samples}/{samples} nonzero PCM samples",
                end_reason.unwrap_or(reason)
            );
        }
        Ok(finished)
    }

    async fn publish(&self, id: Uuid, mut wav: PendingWav) -> Result<u64> {
        ensure!(id == wav.id && wav.data_bytes > 0, "unexpected recording");
        wav.file.seek(SeekFrom::Start(0)).await?;
        wav.file.write_all(&wave_header(wav.data_bytes)).await?;
        wav.file.flush().await?;
        wav.file.sync_all().await?;
        drop(wav.file);
        fs::rename(self.pending_path(id), self.path(id)).await?;
        Ok(duration_ms(wav.data_bytes))
    }

    pub async fn recover(&self) -> Result<()> {
        for call in self.calls.active(None).await? {
            if let Ok(mut meters) = self.meters.lock() {
                meters.remove(&call.id);
            }
            if call.status == CallStatus::Saving
                && call.accepted_at.is_some()
                && call.first_audio_at.is_some()
                && let Ok((_, _, duration)) = self.open_wave(call.id).await
            {
                self.calls
                    .finish(call.id, CallStatus::Saved, Some(duration), None)
                    .await?;
                continue;
            }
            let _ = fs::remove_file(self.pending_path(call.id)).await;
            self.calls.interrupt(call.id).await?;
        }
        Ok(())
    }

    pub async fn open_wave(&self, id: Uuid) -> Result<(File, u64, u64)> {
        let mut file = File::open(self.path(id)).await?;
        let metadata = file.metadata().await?;
        let size = metadata.len();
        ensure!(
            metadata.is_file() && size > HEADER_BYTES as u64,
            "invalid WAV file"
        );
        let mut header = [0; HEADER_BYTES];
        file.read_exact(&mut header).await?;
        let pcm: u32 = (size - HEADER_BYTES as u64).try_into()?;
        ensure!(
            pcm > 0 && pcm.is_multiple_of(2) && pcm <= u32::MAX - 36 && header == wave_header(pcm),
            "invalid WAV header"
        );
        Ok((file, size, duration_ms(pcm)))
    }

    pub async fn waveform(&self, id: Uuid) -> Result<Vec<u16>> {
        let _permit = WAVEFORM_READS.acquire().await?;
        let (mut file, size, _) = self.open_wave(id).await?;
        let samples = (size - HEADER_BYTES as u64) / 2;
        let bins = samples.min(WAVEFORM_BINS);
        let mut peaks = vec![0; bins as usize];
        let mut buffer = vec![0; 32 * 1024];
        let mut offset = 0;
        while offset < samples {
            let bytes = ((samples - offset) * 2).min(buffer.len() as u64) as usize;
            // Read whole samples even if the filesystem reports a short read.
            file.read_exact(&mut buffer[..bytes]).await?;
            for &pair in buffer[..bytes].as_chunks::<2>().0 {
                let amplitude = i16::from_le_bytes(pair).unsigned_abs();
                let bin = &mut peaks[(offset * bins / samples) as usize];
                *bin = (*bin).max(amplitude);
                offset += 1;
            }
        }
        Ok(peaks)
    }
}

impl PendingWav {
    async fn write(&mut self, samples: &[i16]) -> Result<()> {
        let size = u32::try_from(samples.len())?
            .checked_mul(2)
            .context("PCM buffer too large")?;
        let total = self
            .data_bytes
            .checked_add(size)
            .filter(|bytes| *bytes <= u32::MAX - 36)
            .context("WAV exceeds RIFF size limit")?;
        let bytes: Vec<_> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        self.file.write_all(&bytes).await?;
        self.data_bytes = total;
        Ok(())
    }
}

fn duration_ms(data_bytes: u32) -> u64 {
    u64::from(data_bytes) * 1000 / u64::from(SAMPLE_RATE * 2)
}

fn write_error(stage: &'static str, error: &anyhow::Error) -> serde_json::Value {
    let io = error.downcast_ref::<std::io::Error>();
    serde_json::json!({
        "stage": stage,
        "ioKind": io.map(|error| format!("{:?}", error.kind())),
        "osCode": io.and_then(std::io::Error::raw_os_error),
    })
}

fn wave_header(data_bytes: u32) -> [u8; HEADER_BYTES] {
    let mut header = [0; HEADER_BYTES];
    header[..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16_u32.to_le_bytes());
    header[20..22].copy_from_slice(&1_u16.to_le_bytes());
    header[22..24].copy_from_slice(&1_u16.to_le_bytes());
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    header[32..34].copy_from_slice(&2_u16.to_le_bytes());
    header[34..36].copy_from_slice(&16_u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    header
}
