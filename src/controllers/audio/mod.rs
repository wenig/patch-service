mod wav;

use std::{path::PathBuf, time::Duration};

use anyhow::anyhow;
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};
use wav::{WavSpec, WavWriter};

use crate::{Args, controllers::audio::wav::SampleFormat};

/// Write out buffered samples and update the WAV header this often, so that a crash loses at most
/// this much audio. Cheap, and writing continues in the same file.
const FINALIZE_EVERY: Duration = Duration::from_secs(5);

pub struct Samples(Vec<i16>);

impl From<Vec<i16>> for Samples {
    fn from(value: Vec<i16>) -> Self {
        Self(value)
    }
}

pub enum Msg {
    Samples(Samples),
}

pub struct WavActor {
    writer: Option<WavWriter>,
    rec_id: String,
    out_dir: String,
    rate: u32,
}

impl WavActor {
    pub fn new(rec_id: String, rate: u32, args: &Args) -> anyhow::Result<Self> {
        let out_dir = args.out_dir.clone().into_string().map_err(|e| {
            anyhow!(
                "couldn't convert out dir to string: {}",
                e.to_string_lossy()
            )
        })?;

        Ok(Self {
            writer: None,
            rec_id,
            out_dir,
            rate,
        })
    }

    /// Runs the writer in its own task, which logs the error if writing fails.
    pub fn start(self, rx: mpsc::Receiver<Msg>) -> JoinHandle<()> {
        tokio::task::spawn(async move {
            let rec_id = self.rec_id.clone();
            if let Err(e) = self.run(rx).await {
                tracing::error!("wav writer for {rec_id} failed: {e:#}");
            }
        })
    }

    pub async fn run(mut self, rx: mpsc::Receiver<Msg>) -> anyhow::Result<()> {
        self.writer = Some(self.open_file().await?);
        let received = self.receive(rx).await;
        // Finalize even after an error, so what was already written stays readable.
        let finalized = match &mut self.writer {
            Some(w) => w.finalize().await,
            None => Ok(()),
        };
        received.and(finalized)
    }

    async fn receive(&mut self, mut rx: mpsc::Receiver<Msg>) -> anyhow::Result<()> {
        // `interval` would tick immediately, so start one period from now.
        let mut finalize_timer = interval_at(Instant::now() + FINALIZE_EVERY, FINALIZE_EVERY);
        finalize_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Some(Msg::Samples(samples)) => {
                        if let Some(w) = &mut self.writer {
                            w.write_samples(&samples).await?
                        }
                    }
                    None => break, // channel closed: `run` finalizes the file
                },
                _ = finalize_timer.tick() => {
                    if let Some(w) = &mut self.writer {
                        w.finalize().await?
                    }
                }
            }
        }
        Ok(())
    }

    async fn open_file(&self) -> anyhow::Result<WavWriter> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros();
        let rec_id = &self.rec_id;
        let out_dir = &self.out_dir;
        let dir_path = format!("{out_dir}/{rec_id}");
        let path = format!("{dir_path}/{now}.wav");
        std::fs::create_dir_all(&dir_path)?;

        WavWriter::try_new(PathBuf::from(path), build_spec(self.rate)).await
    }
}

pub fn build_spec(rate: u32) -> WavSpec {
    WavSpec {
        channels: 1,
        rate,
        bits: 16,
        format: SampleFormat::Int,
    }
}

#[cfg(test)]
mod tests;
