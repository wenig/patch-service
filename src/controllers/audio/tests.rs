use std::path::PathBuf;

use tokio::sync::mpsc;

use super::*;

fn read_wav(path: &PathBuf) -> (WavSpec, Vec<i16>) {
    let mut reader = hound::WavReader::open(path).expect("open wav");
    let spec = reader.spec();
    let samples = reader
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .expect("read samples");
    (spec, samples)
}

#[test]
fn build_spec_is_mono_s16le() {
    let spec = build_spec(48_000);
    assert_eq!(spec.channels, 1);
    assert_eq!(spec.sample_rate, 48_000);
    assert_eq!(spec.bits_per_sample, 16);
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
}

#[test]
fn build_spec_keeps_arbitrary_rate() {
    assert_eq!(build_spec(8_000).sample_rate, 8_000);
    assert_eq!(build_spec(44_100).sample_rate, 44_100);
}

#[test]
fn samples_from_vec() {
    let Samples(inner) = Samples::from(vec![1, -2, 3]);
    assert_eq!(inner, vec![1, -2, 3]);
}

/// The writer runs on a blocking thread while an async task feeds it, as in the server.
#[tokio::test]
async fn actor_writes_all_samples_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.wav");
    let (tx, rx) = mpsc::channel(4);

    let actor_path = path.clone();
    let actor =
        tokio::task::spawn_blocking(move || wav_writer_actor(rx, build_spec(16_000), &actor_path));

    tx.send(vec![0, 1, -1].into()).await.unwrap();
    tx.send(vec![i16::MAX, i16::MIN].into()).await.unwrap();
    drop(tx); // closing the channel finalizes the file

    actor.await.unwrap().expect("actor succeeds");

    let (spec, samples) = read_wav(&path);
    assert_eq!(spec, build_spec(16_000));
    assert_eq!(samples, vec![0, 1, -1, i16::MAX, i16::MIN]);
}

#[test]
fn actor_with_no_samples_writes_empty_valid_wav() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.wav");
    let (tx, rx) = mpsc::channel(1);
    drop(tx);

    wav_writer_actor(rx, build_spec(8_000), &path).unwrap();

    let (spec, samples) = read_wav(&path);
    assert_eq!(spec.sample_rate, 8_000);
    assert!(samples.is_empty());
}

#[test]
fn actor_ignores_empty_batches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.wav");
    let (tx, rx) = mpsc::channel(4);
    tx.blocking_send(Vec::new().into()).unwrap();
    tx.blocking_send(vec![7].into()).unwrap();
    drop(tx);

    wav_writer_actor(rx, build_spec(8_000), &path).unwrap();

    assert_eq!(read_wav(&path).1, vec![7]);
}

#[test]
fn actor_errors_when_file_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing-dir").join("out.wav");
    let (_tx, rx) = mpsc::channel(1);

    let result = wav_writer_actor(rx, build_spec(8_000), &path);

    assert!(result.is_err());
}
