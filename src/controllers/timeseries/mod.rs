mod agg;

use std::{sync::Arc, time::Duration};

use anyhow::anyhow;
use arrow_array::{ArrayRef, RecordBatch, TimestampMicrosecondArray};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use parquet::{arrow::AsyncArrowWriter, basic::Compression, file::properties::WriterProperties};
use tokio::{
    fs::File,
    sync::mpsc::Receiver,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};

use crate::{
    Args,
    controllers::timeseries::agg::{
        Agg,
        Window,
        band_high::BandHigh,
        band_low::BandLow,
        band_mid::BandMid,
        band_very_high::BandVeryHigh,
        envelope_peak::EnvelopePeak,
        kurtosis::Kurtosis,
        rms::RMS,
        // shaft_1x::Shaft1X, shaft_2x::Shaft2X, shaft_3x::Shaft3X,
    },
};

/// Rows buffered in memory before one Arrow batch is encoded to Parquet.
const BATCH_ROWS: usize = 64 * 1024;
/// Rows per file before rolling over to a new file.
const FILE_ROWS: usize = 10_000_000;
/// Write out whatever is buffered and close the file this often; the next batch opens a new one.
/// Parquet files are only readable once closed, so this bounds what a crash can lose.
const FLUSH_EVERY: Duration = Duration::from_secs(60);
const WINDOW_DURATION: Duration = Duration::from_micros(500_000);

pub struct Point {
    ts: i64,
    value: f64,
}

impl From<(i64, f64)> for Point {
    fn from(value: (i64, f64)) -> Self {
        Point {
            ts: value.0,
            value: value.1,
        }
    }
}

pub enum Msg {
    Points(Vec<Point>),
    // Flush,
    // Shutdown,
}

pub struct TimeseriesWriter {
    rec_id: String,
    out_dir: String,
    schema: SchemaRef,
    window: Window,
    ts: Vec<Vec<i64>>,
    val: Vec<Vec<f64>>,
    file: Option<AsyncArrowWriter<File>>,
    file_rows: usize,
    aggs: Vec<Box<dyn Agg>>,
}

impl TimeseriesWriter {
    pub fn new(rec_id: String, rate: f64, args: &Args) -> anyhow::Result<Self> {
        let out_dir = args.out_dir.clone().into_string().map_err(|e| {
            anyhow!(
                "couldn't convert out dir to string: {}",
                e.to_string_lossy()
            )
        })?;
        let aggs = Self::define_aggs(rate);
        let schema = Self::build_schema(&aggs);

        Ok(Self {
            rec_id,
            out_dir,
            schema,
            window: Window::new(WINDOW_DURATION),
            ts: Vec::with_capacity(BATCH_ROWS),
            val: Vec::with_capacity(BATCH_ROWS),
            file: None,
            file_rows: 0,
            aggs,
        })
    }

    /// Runs the writer in its own task, which logs the error if writing fails.
    pub fn start(self, rx: Receiver<Msg>) -> JoinHandle<()> {
        tokio::task::spawn(async move {
            let rec_id = self.rec_id.clone();
            if let Err(e) = self.run(rx).await {
                tracing::error!("timeseries writer for {rec_id} failed: {e:#}");
            }
        })
    }

    async fn open_file(
        rec_id: &str,
        schema: SchemaRef,
        out_dir: String,
    ) -> anyhow::Result<AsyncArrowWriter<File>> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros();
        let dir_path = format!("{out_dir}/{rec_id}");
        let path = format!("{dir_path}/{now}.parquet");
        std::fs::create_dir_all(&dir_path)?;

        let props = WriterProperties::builder()
            .set_compression(Compression::SNAPPY) // fast; use ZSTD for smaller files
            .set_max_row_group_row_count(Some(1024 * 1024))
            .build();

        let file = File::create(path).await?;
        Ok(AsyncArrowWriter::try_new(file, schema, Some(props))?)
    }

    async fn run(mut self, rx: Receiver<Msg>) -> anyhow::Result<()> {
        let received = self.receive(rx).await;
        // Close even after an error, so what was already written stays readable.
        let closed = self.close().await;
        received.and(closed)
    }

    async fn receive(&mut self, mut rx: Receiver<Msg>) -> anyhow::Result<()> {
        // `interval` would tick immediately, so start one period from now.
        let mut roll_timer = interval_at(Instant::now() + FLUSH_EVERY, FLUSH_EVERY);
        roll_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Some(Msg::Points(points)) => {
                        for p in points {
                            if let Some((ts, val)) = self.window.push(p) {
                                self.ts.push(ts);
                                self.val.push(val);
                            }
                            if self.ts.len() >= BATCH_ROWS {
                                self.write_batch().await?;
                            }
                        }
                    }
                    None => break, // channel closed: `run` closes the file
                },
                _ = roll_timer.tick() => {
                    self.write_batch().await?;
                    self.close_file().await?;
                }
            }
        }
        Ok(())
    }

    async fn write_batch(&mut self) -> anyhow::Result<()> {
        if self.ts.is_empty() {
            return Ok(());
        }

        let ts = std::mem::replace(&mut self.ts, Vec::with_capacity(BATCH_ROWS));
        let val = std::mem::replace(&mut self.val, Vec::with_capacity(BATCH_ROWS));

        let n = ts.len();
        let mut columns: Vec<ArrayRef> = vec![Arc::new(
            TimestampMicrosecondArray::from(
                ts.into_iter()
                    .map(|t| *t.last().unwrap_or(&0_i64))
                    .collect::<Vec<i64>>(),
            )
            .with_timezone("UTC"),
        )];
        columns.extend(self.aggs.iter().map(|a| a.array_ref(&val)));
        let batch = RecordBatch::try_new(self.schema.clone(), columns)?;

        if self.file.is_none() {
            self.file = Some(
                Self::open_file(&self.rec_id, self.schema.clone(), self.out_dir.clone()).await?,
            );
        }

        if let Some(f) = self.file.as_mut() {
            f.write(&batch).await?;
            self.file_rows += n;
            if self.file_rows >= FILE_ROWS {
                self.close_file().await?;
            }
        }

        Ok(())
    }

    async fn close_file(&mut self) -> anyhow::Result<()> {
        self.file_rows = 0;
        if let Some(f) = self.file.take() {
            f.close().await?; // writes the footer
        }
        Ok(())
    }

    async fn close(mut self) -> anyhow::Result<()> {
        if let Some((ts, val)) = self.window.flush() {
            self.ts.push(ts);
            self.val.push(val);
        }
        let written = self.write_batch().await;
        let closed = self.close_file().await;
        written.and(closed)
    }

    fn define_aggs(rate: f64) -> Vec<Box<dyn Agg>> {
        vec![
            Box::new(Kurtosis {}),
            Box::new(RMS {}),
            Box::new(EnvelopePeak { frequency: rate }),
            Box::new(BandLow { frequency: rate }),
            Box::new(BandMid { frequency: rate }),
            Box::new(BandHigh { frequency: rate }),
            Box::new(BandVeryHigh { frequency: rate }),
            // Box::new(Shaft1X {
            //     frequency: rate,
            //     rpm,
            // }),
            // Box::new(Shaft2X {
            //     frequency: rate,
            //     rpm,
            // }),
            // Box::new(Shaft3X {
            //     frequency: rate,
            //     rpm,
            // }),
        ]
    }

    fn build_schema(aggs: &[Box<dyn Agg>]) -> SchemaRef {
        let mut fields = vec![Field::new(
            "ts",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            false,
        )];
        fields.extend(aggs.iter().map(|a| a.schema_field()));
        Arc::new(Schema::new(fields))
    }
}

#[cfg(test)]
mod tests;
