use std::{path::PathBuf, time::SystemTime};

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
    controllers::audio::{Samples, build_spec, wav_writer_actor},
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

async fn handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let mut session: Option<mpsc::Sender<Samples>> = None;

    while let Some(Ok(msg)) = socket.recv().await {
        match msg {
            Message::Text(t) => match serde_json::from_str(&t) {
                Ok(Control::Start { rate, rec }) => {
                    let ts = SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap()
                        .as_micros();
                    tracing::info!("recording started");
                    let spec = build_spec(rate);

                    let (tx, rx) = mpsc::channel(64);
                    let out_dir = state.args.out_dir.clone();

                    tokio::task::spawn_blocking(move || {
                        let out_dir = out_dir.display();
                        if let Err(e) = wav_writer_actor(
                            rx,
                            spec,
                            &PathBuf::from(format!("{out_dir}/{rec}_{ts}.wav")),
                        ) {
                            tracing::error!("error writing wav: {}", e)
                        }
                    });

                    session = Some(tx);
                }
                Ok(Control::End) => {
                    tracing::info!("recording ended");
                    session = None; // closes the channel, so the writer finalizes the file
                }
                Err(e) => tracing::error!("error deserializing control: {}", e),
            },
            Message::Binary(b) => {
                if let Some(wav) = session.as_mut() {
                    let samples: Vec<i16> = b
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|x| i16::from_le_bytes([x[0], x[1]]))
                        .collect();
                    if let Err(e) = wav.send(samples.into()).await {
                        tracing::error!("error sending samples to audio actor: {}", e);
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
