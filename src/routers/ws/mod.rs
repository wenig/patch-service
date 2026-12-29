use std::time::SystemTime;

use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::get,
};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::{
    controllers::{
        audio::{self, WavActor},
        timeseries::{self, TimeseriesWriter},
    },
    routers::AppState,
};

pub fn router(state: AppState) -> Router {
    Router::new().route("/", get(handler)).with_state(state)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Control {
    Start { rate: u32, rec: String }, // format is assumed to be s16le mono
    End,
}

/// Assigns each sample of a recording its timestamp in microseconds since the Unix epoch.
struct SampleClock {
    start_us: i64,
    rate: u32,
    samples: u64,
}

impl SampleClock {
    /// `rate` must be non-zero.
    fn new(start_us: i64, rate: u32) -> Self {
        Self {
            start_us,
            rate,
            samples: 0,
        }
    }

    /// Computed from the sample count, not by adding up a rounded step, so it doesn't drift.
    fn tick(&mut self) -> i64 {
        let ts = self.start_us + (self.samples * 1_000_000 / u64::from(self.rate)) as i64;
        self.samples += 1;
        ts
    }
}

async fn handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let mut wav_sender: Option<mpsc::Sender<audio::Msg>> = None;
    let mut paq_sender: Option<mpsc::Sender<timeseries::Msg>> = None;
    let mut clock: Option<SampleClock> = None;

    while let Some(Ok(msg)) = socket.recv().await {
        match msg {
            Message::Text(t) => match serde_json::from_str(&t) {
                Ok(Control::Start { rate: 0, .. }) => {
                    tracing::error!("ignoring start: sample rate must not be 0")
                }
                Ok(Control::Start { rate, rec }) => {
                    let start_us = SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap()
                        .as_micros() as i64;
                    clock = Some(SampleClock::new(start_us, rate));
                    tracing::info!("recording started");

                    let (tx, rx) = mpsc::channel(64);
                    wav_sender = Some(tx);
                    if let Err(e) =
                        WavActor::new(rec.clone(), rate, &state.args).map(|act| act.start(rx))
                    {
                        tracing::error!("could not start wav actor: {}", e);
                    }

                    let (tx, rx) = mpsc::channel(64);
                    paq_sender = Some(tx);
                    if let Err(e) = TimeseriesWriter::new(rec, rate as f64, &state.args)
                        .map(|act| act.start(rx))
                    {
                        tracing::error!("could not start timeseries actor: {}", e);
                    }
                }
                Ok(Control::End) => {
                    tracing::info!("recording ended");
                    wav_sender = None; // closes the channel, so the writer finalizes the file
                    paq_sender = None;
                }
                Err(e) => tracing::error!("error deserializing control: {}", e),
            },
            Message::Binary(b) => {
                let samples: Vec<i16> = b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|x| i16::from_le_bytes([x[0], x[1]]))
                    .collect();

                if let Some(wav) = wav_sender.as_mut()
                    && let Err(e) = wav.send(audio::Msg::Samples(samples.clone().into())).await
                {
                    tracing::error!("error sending samples to audio actor: {}", e);
                }

                if let (Some(paq), Some(clock)) = (paq_sender.as_mut(), clock.as_mut())
                    && let Err(e) = paq
                        .send(timeseries::Msg::Points(
                            samples
                                .into_iter()
                                .map(|s| (clock.tick(), f64::from(s)).into())
                                .collect(),
                        ))
                        .await
                {
                    tracing::error!("error sending samples to timeseries actor: {}", e)
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
