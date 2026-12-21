mod controllers;
mod routers;

use std::path::PathBuf;

use axum::Router;
use clap::Parser;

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
    let args = Args::parse();

    if let Err(e) = std::fs::create_dir_all(&args.out_dir) {
        tracing::error!("cannot create dirs {}", e)
    }

    let listener = tokio::net::TcpListener::bind(&args.addr).await.unwrap();
    axum::serve(listener, app(args)).await.unwrap();
}

/// Builds the application router. Shared by `main` and the tests.
pub(crate) fn app(args: Args) -> Router {
    Router::new().nest("/ws", routers::ws::router(AppState::new(args)))
}
