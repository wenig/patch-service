use std::path::Path;

use arrow_array::cast::AsArray;
use arrow_array::types::{Float64Type, TimestampMicrosecondType};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tokio::sync::mpsc;

use super::*;

fn writer(out_dir: &Path) -> TimeseriesWriter {
    writer_with_rate(out_dir, 16_000.0)
}

fn writer_with_rate(out_dir: &Path, rate: f64) -> TimeseriesWriter {
    let args = Args {
        addr: String::new(),
        out_dir: out_dir.to_path_buf(),
    };
    TimeseriesWriter::new("rec".into(), rate, &args).unwrap()
}

/// Runs a writer to completion on `msgs`.
async fn write(out_dir: &Path, msgs: Vec<Msg>) -> anyhow::Result<()> {
    write_with_rate(out_dir, 16_000.0, msgs).await
}

/// Like `write`, but with a custom sample rate.
async fn write_with_rate(out_dir: &Path, rate: f64, msgs: Vec<Msg>) -> anyhow::Result<()> {
    let (tx, rx) = mpsc::channel(msgs.len().max(1));
    for msg in msgs {
        tx.send(msg).await.ok().unwrap();
    }
    drop(tx); // closing the channel closes the file
    writer_with_rate(out_dir, rate).run(rx).await
}

fn points(range: std::ops::Range<i64>) -> Msg {
    Msg::Points(range.map(|i| (i, i as f64 / 2.0).into()).collect())
}

/// Reads every file in the recording's folder, oldest first. Panics if one isn't closed.
fn read_files(out_dir: &Path) -> Vec<(Vec<i64>, Vec<f64>)> {
    let Ok(dir) = std::fs::read_dir(out_dir.join("rec")) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = dir.map(|e| e.unwrap().path()).collect();
    paths.sort();
    paths.iter().map(|p| read_file(p)).collect()
}

/// Reads the ts column (0) and the first agg column (1, kurtosis).
fn read_file(path: &Path) -> (Vec<i64>, Vec<f64>) {
    let file = std::fs::File::open(path).unwrap();
    let reader = ParquetRecordBatchReaderBuilder::try_new(file).expect("closed parquet file");
    let (mut ts, mut val) = (Vec::new(), Vec::new());
    for batch in reader.build().unwrap() {
        let batch = batch.unwrap();
        ts.extend_from_slice(
            batch
                .column(0)
                .as_primitive::<TimestampMicrosecondType>()
                .values(),
        );
        val.extend_from_slice(batch.column(1).as_primitive::<Float64Type>().values());
    }
    (ts, val)
}

/// Like `read_files`, but returns each file's ts column plus every agg column.
fn read_files_all_columns(out_dir: &Path) -> Vec<(Vec<i64>, Vec<Vec<f64>>)> {
    let Ok(dir) = std::fs::read_dir(out_dir.join("rec")) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = dir.map(|e| e.unwrap().path()).collect();
    paths.sort();
    paths.iter().map(|p| read_file_all_columns(p)).collect()
}

fn read_file_all_columns(path: &Path) -> (Vec<i64>, Vec<Vec<f64>>) {
    let file = std::fs::File::open(path).unwrap();
    let reader = ParquetRecordBatchReaderBuilder::try_new(file).expect("closed parquet file");
    let (mut ts, mut aggs) = (Vec::new(), Vec::new());
    for batch in reader.build().unwrap() {
        let batch = batch.unwrap();
        ts.extend_from_slice(
            batch
                .column(0)
                .as_primitive::<TimestampMicrosecondType>()
                .values(),
        );
        if aggs.is_empty() {
            aggs = (1..batch.num_columns()).map(|_| Vec::new()).collect();
        }
        for (i, agg) in aggs.iter_mut().enumerate() {
            agg.extend_from_slice(batch.column(i + 1).as_primitive::<Float64Type>().values());
        }
    }
    (ts, aggs)
}

/// One point per window hop (ts = i * hop, value = i), so each push after the first
/// rolls a window and emits the previous two merged.
fn hop_points(range: std::ops::Range<i64>) -> Msg {
    let hop = WINDOW_DURATION.as_micros() as i64;
    Msg::Points(range.map(|i| (i * hop, i as f64).into()).collect())
}

/// What emitted windows read back as: one row per emission, with ts = the emission's
/// last ts (j * hop) and the first agg column (kurtosis) in `val` — every emitted
/// window holds two points, whose kurtosis is exactly 1.0.
fn window_columns(range: std::ops::Range<i64>) -> (Vec<i64>, Vec<f64>) {
    let hop = WINDOW_DURATION.as_micros() as i64;
    (
        range.clone().map(|j| j * hop).collect(),
        range.map(|_| 1.0).collect(),
    )
}

#[tokio::test]
async fn writes_partial_full_and_multiple_batches() {
    let full = BATCH_ROWS as i64;
    // hop_points(0..n) emits n-1 windows: n-2 on rolls during receive, plus the flushed tail.
    for n in [2, full, 2 * full + 10] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), vec![hop_points(0..n)]).await.unwrap();
        assert!(
            read_files(dir.path()) == [window_columns(1..n)],
            "wrong data for {n} points"
        );
    }
}

/// Time is paused, so tokio skips ahead to the next timer whenever everything is idle.
#[tokio::test(start_paused = true)]
async fn rolls_to_a_new_file_every_period() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel(4);
    let run = tokio::spawn(writer(dir.path()).run(rx));

    // Points one hop apart: the third point rolls and emits the first window.
    tx.send(hop_points(0..3)).await.ok().unwrap();
    tokio::time::sleep(FLUSH_EVERY / 2).await;
    assert!(read_files(dir.path()).is_empty(), "rolled too early");

    // The first file is readable while the recording is still running.
    tokio::time::sleep(FLUSH_EVERY).await;
    assert_eq!(read_files(dir.path()), [window_columns(1..2)]);

    // Periods without points don't create files.
    tokio::time::sleep(FLUSH_EVERY * 3).await;
    assert_eq!(read_files(dir.path()).len(), 1);

    tx.send(hop_points(3..4)).await.ok().unwrap();
    drop(tx);
    run.await.unwrap().unwrap();
    assert_eq!(
        read_files(dir.path()),
        [window_columns(1..2), window_columns(2..4)]
    );
}

#[tokio::test(start_paused = true)]
async fn roll_errors_are_returned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rec"), "a file, not a directory").unwrap();
    let (tx, rx) = mpsc::channel(1);
    // Enough points to roll a window, so the first roll tries to write a batch.
    tx.send(hop_points(0..3)).await.ok().unwrap();

    // `tx` stays open, so only the timer can end the run.
    let run = writer(dir.path()).run(rx);
    let result = tokio::time::timeout(FLUSH_EVERY * 2, run).await;
    assert!(result.expect("stops on the first roll").is_err());
}

#[tokio::test]
async fn no_points_writes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), vec![]).await.unwrap();
    assert!(!dir.path().join("rec").exists());
}

#[tokio::test]
async fn write_errors_are_returned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rec"), "a file, not a directory").unwrap();

    // Fails while closing, and while receiving.
    for msgs in [vec![points(0..1)], vec![points(0..BATCH_ROWS as i64)]] {
        assert!(write(dir.path(), msgs).await.is_err());
    }
}

/// 28 samples is the smallest window the band filters accept (sosfiltfilt needs
/// len > 27). At 12 kHz a 28-sample spectrum still has a bin inside the envelope
/// peak's 20-500 Hz search range (428 Hz) and every band edge stays below the
/// Nyquist clamp (0.45 * fs = 5_400 Hz), so all agg columns come out defined.
#[tokio::test]
async fn smallest_filterable_window_has_no_nan() {
    let dir = tempfile::tempdir().unwrap();
    // All 28 points fit in one hop, so the flush emits them as a single window.
    write_with_rate(dir.path(), 12_000.0, vec![points(0..28)])
        .await
        .unwrap();

    let files = read_files_all_columns(dir.path());
    assert_eq!(files.len(), 1);
    let (ts, aggs) = &files[0];
    assert_eq!(*ts, vec![27]); // the window's last ts
    assert_eq!(aggs.len(), 7); // one column per agg
    for col in aggs {
        assert_eq!(col.len(), 1, "one row per emission");
        assert!(!col[0].is_nan(), "NaN in agg column: {col:?}");
    }
}
