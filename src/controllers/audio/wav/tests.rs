use super::*;

async fn writer(path: PathBuf) -> WavWriter {
    let spec = WavSpec {
        channels: 1,
        rate: 8_000,
        bits: 16,
        format: SampleFormat::Int,
    };
    WavWriter::try_new(path, spec).await.unwrap()
}

fn read(path: &PathBuf) -> Vec<i16> {
    let mut reader = hound::WavReader::open(path).unwrap();
    reader.samples().collect::<Result<_, _>>().unwrap()
}

#[tokio::test]
async fn can_keep_writing_after_finalize() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.wav");
    let mut w = writer(path.clone()).await;

    w.write_samples(&vec![1, 2].into()).await.unwrap();
    w.finalize().await.unwrap();
    assert_eq!(read(&path), [1, 2]);

    w.write_samples(&vec![3].into()).await.unwrap();
    w.finalize().await.unwrap();
    assert_eq!(read(&path), [1, 2, 3]);
}

#[tokio::test]
async fn samples_over_the_size_limit_are_rejected_and_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.wav");
    let mut w = writer(path.clone()).await;
    let nearly_full = u32::MAX - 36 - 1; // one byte left, a sample needs two
    w.data_len = nearly_full;

    assert!(w.write_samples(&vec![1].into()).await.is_err());
    w.finalize().await.unwrap();

    let header = std::fs::read(&path).unwrap();
    assert_eq!(header.len(), 44);
    assert_eq!(header[4..8], (nearly_full + 36).to_le_bytes());
    assert_eq!(header[40..44], nearly_full.to_le_bytes());
}
