use std::path::Path;

use super::*;

fn actor(out_dir: &Path, rate: u32) -> WavActor {
    let args = Args {
        addr: String::new(),
        out_dir: out_dir.to_path_buf(),
    };
    WavActor::new("rec".into(), rate, &args).unwrap()
}

/// Runs an actor to completion on `batches` and reads back the one file it wrote.
/// Uses `hound` so our own WAV writer is checked by an independent reader.
async fn record(rate: u32, batches: Vec<Vec<i16>>) -> (hound::WavSpec, Vec<i16>) {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel(4);
    let run = tokio::spawn(actor(dir.path(), rate).run(rx));
    for batch in batches {
        tx.send(Msg::Samples(batch.into())).await.ok().unwrap();
    }
    drop(tx); // closing the channel finalizes the file
    run.await.unwrap().expect("actor succeeds");

    read_recording(dir.path())
}

fn read_recording(out_dir: &Path) -> (hound::WavSpec, Vec<i16>) {
    let files: Vec<_> = std::fs::read_dir(out_dir.join("rec"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let mut reader = hound::WavReader::open(&files[0]).expect("open wav");
    let spec = reader.spec();
    let samples = reader.samples().collect::<Result<_, _>>().unwrap();
    (spec, samples)
}

#[tokio::test]
async fn writes_all_samples_in_order_as_mono_s16le() {
    let (spec, samples) = record(16_000, vec![vec![0, 1, -1], vec![i16::MAX, i16::MIN]]).await;

    assert_eq!(spec.channels, 1);
    assert_eq!(spec.sample_rate, 16_000);
    assert_eq!(spec.bits_per_sample, 16);
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
    assert_eq!(samples, [0, 1, -1, i16::MAX, i16::MIN]);
}

#[tokio::test]
async fn no_samples_writes_empty_valid_wav() {
    let (spec, samples) = record(8_000, vec![]).await;
    assert_eq!(spec.sample_rate, 8_000);
    assert!(samples.is_empty());
}

#[tokio::test]
async fn ignores_empty_batches() {
    assert_eq!(record(8_000, vec![vec![], vec![7]]).await.1, [7]);
}

/// Time is paused, so tokio skips ahead to the next timer whenever everything is idle.
#[tokio::test(start_paused = true)]
async fn is_readable_while_still_recording() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel(4);
    let run = tokio::spawn(actor(dir.path(), 8_000).run(rx));

    tx.send(Msg::Samples(vec![1, 2].into())).await.ok().unwrap();
    tokio::time::sleep(FINALIZE_EVERY * 3 / 2).await;
    assert_eq!(read_recording(dir.path()).1, [1, 2]);

    tx.send(Msg::Samples(vec![3].into())).await.ok().unwrap();
    tokio::time::sleep(FINALIZE_EVERY).await;
    assert_eq!(read_recording(dir.path()).1, [1, 2, 3]);

    tx.send(Msg::Samples(vec![4].into())).await.ok().unwrap();
    drop(tx);
    run.await.unwrap().unwrap();
    assert_eq!(read_recording(dir.path()).1, [1, 2, 3, 4]);
}

#[tokio::test]
async fn errors_when_file_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("rec"), "a file, not a directory").unwrap();
    let (_tx, rx) = mpsc::channel(1);

    assert!(actor(dir.path(), 8_000).run(rx).await.is_err());
}
