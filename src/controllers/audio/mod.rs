use std::path::PathBuf;

use anyhow::anyhow;
use hound::{WavSpec, WavWriter};
use tokio::sync::mpsc;

pub struct Samples(Vec<i16>);

impl From<Vec<i16>> for Samples {
    fn from(value: Vec<i16>) -> Self {
        Self(value)
    }
}

/// Writes incoming samples to `path` until the channel closes, then finalizes the file.
///
/// Blocking: run it on a blocking thread (`tokio::task::spawn_blocking`), never on an async worker.
pub fn wav_writer_actor(
    mut rx: mpsc::Receiver<Samples>,
    spec: WavSpec,
    path: &PathBuf,
) -> anyhow::Result<()> {
    let mut writer = WavWriter::create(path, spec).map_err(|e| anyhow!(e.to_string()))?;

    while let Some(Samples(samples)) = rx.blocking_recv() {
        for &s in &samples {
            if let Err(e) = writer.write_sample(s) {
                tracing::error!("error writing sample: {}", e)
            }
            if let Err(e) = writer.flush() {
                tracing::error!("error flushing wav: {}", e)
            }
        }
    }

    writer.finalize().map_err(|e| anyhow!(e.to_string()))
}

pub fn build_spec(rate: u32) -> WavSpec {
    hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    }
}

#[cfg(test)]
mod tests;
