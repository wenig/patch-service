mod controllers;
mod routers;

use std::path::PathBuf;

use axum::Router;
use clap::Parser;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;
use tracing_subscriber::EnvFilter;

use crate::routers::AppState;

/// WebSocket audio recorder
#[derive(Parser, Debug, Clone)]
#[command(version, about)]
struct Args {
    /// Address to listen on
    #[arg(short, long, default_value = "0.0.0.0:3000")]
    addr: String,

    /// Directory for .wav and .parquet files
    #[arg(short, long, default_value = "recordings")]
    pub out_dir: PathBuf,
}

#[tokio::main]
async fn main() {
    setup_tracing();

    let args = Args::parse();

    if let Err(e) = std::fs::create_dir_all(&args.out_dir) {
        tracing::error!("cannot create dirs {}", e)
    }

    let listener = tokio::net::TcpListener::bind(&args.addr).await.unwrap();
    tracing::info!(
        "listening on {}:{}",
        local_ip_address::local_ip().unwrap(),
        listener.local_addr().unwrap().port()
    );
    axum::serve(listener, app(args)).await.unwrap();
}

fn setup_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
}

/// Builds the application router. Shared by `main` and the tests.
pub(crate) fn app(args: Args) -> Router {
    Router::new()
        .nest("/ws", routers::ws::router(AppState::new(args)))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
}
