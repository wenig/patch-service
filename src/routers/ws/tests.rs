//! End-to-end tests: a real server on a random port, driven by a WebSocket test client.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use arrow_array::{
    cast::AsArray,
    types::{Float64Type, TimestampMicrosecondType},
};
use futures_util::SinkExt;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message as WsMessage,
};

use super::SampleClock;
use crate::{Args, app};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

const TIMEOUT: Duration = Duration::from_secs(5);

/// A running server writing into its own temp directory.
struct TestServer {
    addr: SocketAddr,
    out_dir: TempDir,
}

impl TestServer {
    async fn start() -> Self {
        let out_dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let args = Args {
            addr: addr.to_string(),
            out_dir: out_dir.path().to_path_buf(),
        };
        tokio::spawn(async move { axum::serve(listener, app(args)).await.unwrap() });
        Self { addr, out_dir }
    }

    async fn connect(&self) -> Client {
        let (client, _) = connect_async(format!("ws://{}/ws", self.addr))
            .await
            .expect("websocket handshake");
        client
    }

    fn wav_files(&self) -> Vec<PathBuf> {
        recorded_files(self.out_dir.path(), "wav")
    }

    /// Waits until one closed parquet file exists and returns its timestamps and values.
    async fn wait_for_parquet(&self) -> (Vec<i64>, Vec<f64>) {
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let files = recorded_files(self.out_dir.path(), "parquet");
                if let Some(columns) = files.first().and_then(|p| read_closed_parquet(p)) {
                    return columns;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a closed parquet file")
    }

    /// Waits until `count` finalized wav files exist and returns their samples, sorted by path.
    async fn wait_for_wavs(&self, count: usize) -> Vec<(hound::WavSpec, Vec<i16>)> {
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let files = self.wav_files();
                if files.len() == count {
                    let read: Option<Vec<_>> =
                        files.iter().map(|p| read_finalized_wav(p)).collect();
                    if let Some(wavs) = read {
                        return wavs;
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {count} finalized wav file(s) in {:?}, found {:?}",
                self.out_dir.path(),
                self.wav_files()
            )
        })
    }
}

/// Files are written to `<out_dir>/<rec>/<timestamp>.<extension>`.
fn recorded_files(out_dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(out_dir)
        .unwrap()
        .flat_map(|rec| std::fs::read_dir(rec.unwrap().path()).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == extension))
        .collect();
    files.sort();
    files
}

/// Returns `None` while the writer has not finalized the header yet.
fn read_finalized_wav(path: &Path) -> Option<(hound::WavSpec, Vec<i16>)> {
    let mut reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    let data_bytes = std::fs::metadata(path).ok()?.len().saturating_sub(44);
    // The header length only matches the data on disk after `finalize`.
    if u64::from(reader.len()) * 2 != data_bytes {
        return None;
    }
    let samples = reader
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some((spec, samples))
}

/// Returns `None` while the writer has not written the footer yet.
fn read_closed_parquet(path: &Path) -> Option<(Vec<i64>, Vec<f64>)> {
    let file = std::fs::File::open(path).ok()?;
    let reader = ParquetRecordBatchReaderBuilder::try_new(file).ok()?;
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
    Some((ts, val))
}

fn pcm(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

async fn send_start(client: &mut Client, rate: u32) {
    send_start_named(client, rate, "test").await;
}

async fn send_start_named(client: &mut Client, rate: u32, rec: &str) {
    let msg = format!(r#"{{"type":"start","rate":{rate},"rec":"{rec}"}}"#);
    client.send(WsMessage::text(msg)).await.unwrap();
}

async fn send_end(client: &mut Client) {
    client
        .send(WsMessage::text(r#"{"type":"end"}"#))
        .await
        .unwrap();
}

async fn send_pcm(client: &mut Client, samples: &[i16]) {
    client.send(WsMessage::binary(pcm(samples))).await.unwrap();
}

#[test]
fn sample_clock_does_not_drift() {
    let mut clock = SampleClock::new(1_000, 44_100);
    let ts: Vec<i64> = (0..=44_100 * 60).map(|_| clock.tick()).collect();

    assert_eq!(ts[..4], [1_000, 1_022, 1_045, 1_068]);
    assert_eq!(ts[44_100 * 60], 1_000 + 60_000_000); // exactly one minute later
}

#[tokio::test]
async fn records_start_data_end_into_wav() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start(&mut client, 16_000).await;
    send_pcm(&mut client, &[0, 1, -1, 1000, i16::MAX, i16::MIN]).await;
    send_end(&mut client).await;

    let wavs = server.wait_for_wavs(1).await;
    let (spec, samples) = &wavs[0];
    assert_eq!(spec.sample_rate, 16_000);
    assert_eq!(spec.channels, 1);
    assert_eq!(spec.bits_per_sample, 16);
    assert_eq!(samples, &[0, 1, -1, 1000, i16::MAX, i16::MIN]);
}

#[tokio::test]
async fn records_timestamped_samples_into_parquet() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start(&mut client, 16_000).await;
    // At 16 kHz the 500 ms window hop is 8_000 samples, so these two frames roll three
    // windows. Each emission becomes one parquet row: ts = the emission's last
    // timestamp, then one column per agg (kurtosis first) computed over the emission's
    // samples — the merged window pairs [0..16_000), [8_000..24_000), [16_000..=24_000).
    send_pcm(
        &mut client,
        &(0..16_000).map(|i| i as i16).collect::<Vec<_>>(),
    )
    .await;
    send_pcm(
        &mut client,
        &(16_000..=24_000).map(|i| i as i16).collect::<Vec<_>>(),
    )
    .await;
    send_end(&mut client).await;

    let (ts, val) = server.wait_for_parquet().await;
    // Column 1 is the first agg (kurtosis), computed over each emission's samples.
    let all: Vec<f64> = (0..=24_000i32).map(f64::from).collect();
    let expected: Vec<f64> = [&all[0..16_000], &all[8_000..24_000], &all[16_000..=24_000]]
        .into_iter()
        .map(|w| vibrations::kurtosis_value(w).unwrap())
        .collect();
    assert_eq!(val, expected);
    // ts holds each emission's last timestamp; sample times are floored to 62.5 us
    // steps, so the last one is 1_500_000 - 999_937 = 500_063 past the first row.
    let offsets: Vec<_> = ts.iter().map(|t| t - ts[0]).collect();
    assert_eq!(offsets, [0, 500_000, 500_063]);
}

#[tokio::test]
async fn concatenates_multiple_binary_frames() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start(&mut client, 48_000).await;
    let mut expected = Vec::new();
    for chunk in 0..20i16 {
        let frame: Vec<i16> = (0..160).map(|i| chunk * 160 + i).collect();
        send_pcm(&mut client, &frame).await;
        expected.extend(frame);
    }
    send_end(&mut client).await;

    let wavs = server.wait_for_wavs(1).await;
    assert_eq!(wavs[0].0.sample_rate, 48_000);
    assert_eq!(wavs[0].1, expected);
}

#[tokio::test]
async fn drops_trailing_odd_byte_of_a_frame() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start(&mut client, 8_000).await;
    let mut bytes = pcm(&[5, -5]);
    bytes.push(0xAB);
    client.send(WsMessage::binary(bytes)).await.unwrap();
    send_end(&mut client).await;

    assert_eq!(server.wait_for_wavs(1).await[0].1, vec![5, -5]);
}

#[tokio::test]
async fn ignores_audio_before_start() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_pcm(&mut client, &[111, 222]).await;
    send_start(&mut client, 8_000).await;
    send_pcm(&mut client, &[3, 4]).await;
    send_end(&mut client).await;

    assert_eq!(server.wait_for_wavs(1).await[0].1, vec![3, 4]);
}

#[tokio::test]
async fn invalid_control_messages_do_not_break_the_session() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    for bad in [
        "not json",
        r#"{"type":"pause"}"#,
        r#"{"type":"start"}"#,
        r#"{"type":"start","rate":8000}"#,
        r#"{"type":"start","rate":0,"rec":"test"}"#,
        r#"{"type":"start","rec":"test"}"#,
        r#"{"rate":8000}"#,
    ] {
        client.send(WsMessage::text(bad)).await.unwrap();
    }
    send_start(&mut client, 22_050).await;
    send_pcm(&mut client, &[42]).await;
    send_end(&mut client).await;

    let wavs = server.wait_for_wavs(1).await;
    assert_eq!(wavs[0].0.sample_rate, 22_050);
    assert_eq!(wavs[0].1, vec![42]);
}

#[tokio::test]
async fn file_is_named_by_timestamp_in_recording_folder() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start_named(&mut client, 8_000, "kitchen").await;
    send_pcm(&mut client, &[1]).await;
    send_end(&mut client).await;
    server.wait_for_wavs(1).await;

    let files = server.wav_files();
    assert_eq!(
        files[0].parent().unwrap(),
        server.out_dir.path().join("kitchen")
    );
    let ts = files[0].file_stem().unwrap().to_str().unwrap();
    assert!(ts.parse::<u128>().is_ok(), "not a timestamp: {ts}");
}

/// `end` stops the recording but keeps the connection open for the next one.
#[tokio::test]
async fn one_connection_can_make_several_recordings() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start_named(&mut client, 8_000, "a").await;
    send_pcm(&mut client, &[1, 2]).await;
    send_end(&mut client).await;
    send_pcm(&mut client, &[99]).await; // between recordings: must not be recorded
    send_start_named(&mut client, 16_000, "b").await;
    send_pcm(&mut client, &[3]).await;
    send_end(&mut client).await;
    client.close(None).await.unwrap();

    let wavs = server.wait_for_wavs(2).await;
    assert_eq!((wavs[0].0.sample_rate, &wavs[0].1), (8_000, &vec![1, 2]));
    assert_eq!((wavs[1].0.sample_rate, &wavs[1].1), (16_000, &vec![3]));
}

#[tokio::test]
async fn client_close_without_end_still_finalizes_wav() {
    let server = TestServer::start().await;
    let mut client = server.connect().await;

    send_start(&mut client, 8_000).await;
    send_pcm(&mut client, &[9, 8, 7]).await;
    client.close(None).await.unwrap();

    assert_eq!(server.wait_for_wavs(1).await[0].1, vec![9, 8, 7]);
}

#[tokio::test]
async fn concurrent_clients_write_separate_files() {
    let server = TestServer::start().await;
    let mut a = server.connect().await;
    let mut b = server.connect().await;

    send_start(&mut a, 8_000).await;
    tokio::time::sleep(Duration::from_millis(5)).await; // file names are microsecond timestamps
    send_start(&mut b, 8_000).await;
    send_pcm(&mut a, &[1, 1]).await;
    send_pcm(&mut b, &[2, 2, 2]).await;
    send_end(&mut a).await;
    send_end(&mut b).await;

    let mut lens: Vec<_> = server
        .wait_for_wavs(2)
        .await
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    lens.sort();
    assert_eq!(lens, vec![vec![1, 1], vec![2, 2, 2]]);
}

#[tokio::test]
async fn unknown_path_rejects_upgrade() {
    let server = TestServer::start().await;
    let result = connect_async(format!("ws://{}/nope", server.addr)).await;
    assert!(result.is_err());
}
