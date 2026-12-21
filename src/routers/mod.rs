use crate::Args;

pub mod ws;

#[derive(Clone)]
pub struct AppState {
    args: Args,
}

impl AppState {
    pub fn new(args: Args) -> Self {
        Self { args }
    }
}
