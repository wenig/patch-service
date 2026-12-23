use std::path::Path;

use arrow_array::cast::AsArray;
use arrow_array::types::{Float64Type, TimestampMicrosecondType};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tokio::sync::mpsc;

use super::*;

fn writer(out_dir: &Path) -> TimeseriesWriter {
    let args = Args {
        addr: String::new(),
        out_dir: out_dir.to_path_buf(),
    };
    TimeseriesWriter::new("rec".into(), &args).unwrap()
}

/// Runs a writer to completion on `msgs`.
async fn write(out_dir: &Path, msgs: Vec<Msg>) -> anyhow::Result<()> {
    let (tx, rx) = mpsc::channel(msgs.len().max(1));
    for msg in msgs {
        tx.send(msg).await.ok().unwrap();
    }
    drop(tx); // closing the channel closes the file
    writer(out_dir).run(rx).await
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

/// What a file holding `points(range)` reads back as.
fn columns(range: std::ops::Range<i64>) -> (Vec<i64>, Vec<f64>) {
    (
        range.clone().collect(),
        range.map(|i| i as f64 / 2.0).collect(),
    )
}

#[tokio::test]
async fn writes_partial_full_and_multiple_batches() {
    let full = BATCH_ROWS as i64;
    for n in [1, full, 2 * full + 10] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), vec![points(0..n)]).await.unwrap();
        assert!(
            read_files(dir.path()) == [columns(0..n)],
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

    tx.send(points(0..10)).await.ok().unwrap();
    tokio::time::sleep(FLUSH_EVERY / 2).await;
    assert!(read_files(dir.path()).is_empty(), "rolled too early");

    // The first file is readable while the recording is still running.
    tokio::time::sleep(FLUSH_EVERY).await;
    assert_eq!(read_files(dir.path()), [columns(0..10)]);

    // Periods without points don't create files.
    tokio::time::sleep(FLUSH_EVERY * 3).await;
    assert_eq!(read_files(dir.path()).len(), 1);

    tx.send(points(10..15)).await.ok().unwrap();
    drop(tx);
    run.await.unwrap().unwrap();
    assert_eq!(read_files(dir.path()), [columns(0..10), columns(10..15)]);
}

#[tokio::test(start_paused = true)]
async fn roll_errors_are_returned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rec"), "a file, not a directory").unwrap();
    let (tx, rx) = mpsc::channel(1);
    tx.send(points(0..1)).await.ok().unwrap();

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
