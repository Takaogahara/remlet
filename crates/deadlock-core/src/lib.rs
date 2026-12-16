pub mod analytics;
pub mod api_client;
pub mod config;
pub mod db;
pub mod local_game;
pub mod scoreboard_ocr;
pub mod sourcetv;
pub mod steam_ingest;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
