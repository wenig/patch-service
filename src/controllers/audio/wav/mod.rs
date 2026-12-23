use std::{io::SeekFrom, path::PathBuf};
use tokio::{
    fs::File,
    io::{AsyncSeekExt, AsyncWriteExt, BufWriter},
};

use crate::controllers::audio::Samples;

#[derive(Debug, Clone, Copy)]
pub enum SampleFormat {
    // Float, // WAVE_FORMAT_IEEE_FLOAT
    Int, // WAVE_FORMAT_PCM
}

impl SampleFormat {
    pub fn to_tag(self) -> u16 {
        match self {
            SampleFormat::Int => 1,
            // SampleFormat::Float => 3,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WavSpec {
    pub channels: u16,
    pub rate: u32,
    pub bits: u16,
    pub format: SampleFormat,
}

pub struct WavWriter {
    buf_writer: BufWriter<File>,
    data_len: u32,
    scratch: Vec<u8>, // reused for every batch
}

impl WavWriter {
    pub async fn try_new(path: PathBuf, spec: WavSpec) -> anyhow::Result<Self> {
        anyhow::ensure!(
            matches!(
                (spec.format, spec.bits),
                (SampleFormat::Int, 8 | 16 | 24 | 32) // | (SampleFormat::Float, 32 | 64)
            ),
            "unsupported format/bits combination: {:?}",
            spec
        );
        let mut buf_writer = BufWriter::new(File::create(path).await?);
        buf_writer.write_all(&wav_header(&spec, 0)).await?;
        Ok(Self {
            buf_writer,
            data_len: 0,
            scratch: Vec::new(),
        })
    }

    pub async fn write_samples(&mut self, samples: &Samples) -> anyhow::Result<()> {
        self.scratch.clear();
        self.scratch.reserve(samples.0.len() * 2);
        for s in &samples.0 {
            self.scratch.extend_from_slice(&s.to_le_bytes());
        }
        let n = u32::try_from(self.scratch.len())?;
        let data_len = self
            .data_len
            .checked_add(n)
            .filter(|len| *len <= u32::MAX - 36) // the RIFF size field holds 36 + data_len
            .ok_or_else(|| anyhow::anyhow!("WAV file would exceed 4 GB"))?;
        self.buf_writer.write_all(&self.scratch).await?;
        self.data_len = data_len; // only count samples that were written
        Ok(())
    }

    /// Patch the header sizes so the file is valid up to this point.
    /// Safe to call repeatedly; writing can continue afterwards.
    pub async fn finalize(&mut self) -> anyhow::Result<()> {
        self.buf_writer.seek(SeekFrom::Start(4)).await?;
        self.buf_writer
            .write_all(&(36 + self.data_len).to_le_bytes())
            .await?;
        self.buf_writer.seek(SeekFrom::Start(40)).await?;
        self.buf_writer
            .write_all(&self.data_len.to_le_bytes())
            .await?;
        self.buf_writer.seek(SeekFrom::End(0)).await?; // back to the end for further writes
        self.buf_writer.flush().await?;
        Ok(())
    }
}

fn wav_header(spec: &WavSpec, data_len: u32) -> [u8; 44] {
    let block_align = spec.channels * spec.bits / 8;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&spec.format.to_tag().to_le_bytes());
    h[22..24].copy_from_slice(&spec.channels.to_le_bytes());
    h[24..28].copy_from_slice(&spec.rate.to_le_bytes());
    h[28..32].copy_from_slice(&(spec.rate * block_align as u32).to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&spec.bits.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

#[cfg(test)]
mod tests;
