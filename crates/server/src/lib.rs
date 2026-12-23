//! The Shelfphonic server. See docs/architecture for how the modules fit together.

mod api;
mod audit;
pub mod auth;
pub mod catalog;
pub mod config;
pub mod db;
pub mod error;
pub mod jobs;
mod progress;
pub mod scanner;
mod web;

use std::sync::Arc;

use anyhow::Context;
use axum::Router;

use auth::Auth;
use config::Config;
use db::Db;
use jobs::Jobs;

pub struct App {
    pub config: Config,
    pub db: Db,
    pub auth: Auth,
    pub jobs: Jobs,
    started_at: i64,
}

impl App {
    /// Opens the data directory and starts the job worker.
    pub async fn start(mut config: Config) -> anyhow::Result<Arc<Self>> {
        config.validate()?;
        std::fs::create_dir_all(config.covers_dir())
            .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
        let db = Db::open(&config.database_path()).await?;
        let app = Arc::new(Self {
            auth: Auth::new(db.clone(), &config.key_path())?,
            jobs: Jobs::new(db.clone()),
            started_at: db::now_ms(),
            config,
            db,
        });
        let recovered = app.jobs.recover().await?;
        if recovered > 0 {
            tracing::info!(recovered, "continuing jobs interrupted by the last shutdown");
        }
        tokio::spawn(jobs::work(Arc::downgrade(&app)));
        Ok(app)
    }

    pub fn router(self: &Arc<Self>) -> Router {
        web::with_client(api::router(self.clone()))
    }
}

pub fn openapi_json() -> String {
    api::openapi().to_pretty_json().unwrap_or_default()
}
