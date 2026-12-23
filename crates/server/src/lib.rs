//! The Shelfphonic server. See docs/architecture for how the modules fit together.

mod abs;
mod api;
mod audit;
pub mod auth;
mod bookmarks;
pub mod catalog;
pub mod config;
pub mod db;
mod delivery;
pub mod error;
mod import;
pub mod jobs;
mod listening;
mod lists;
mod progress;
pub mod scanner;
mod web;

use std::sync::Arc;

use anyhow::Context;
use axum::Router;
use tokio::sync::broadcast;

use auth::{Auth, Viewer};
use config::Config;
use db::Db;
use jobs::Jobs;

pub struct App {
    pub config: Config,
    pub db: Db,
    pub auth: Auth,
    pub jobs: Jobs,
    /// Held while an import runs, so that there is only one.
    importing: tokio::sync::Mutex<()>,
    started_at: i64,
    changes: broadcast::Sender<ProgressChanged>,
}

/// Someone's position moved. Open apps of the same person want to know.
#[derive(Debug, Clone)]
struct ProgressChanged {
    user_id: String,
    edition_id: String,
    listening_session: Option<String>,
}

impl App {
    /// Opens the data directory and starts the job worker.
    pub async fn start(mut config: Config) -> anyhow::Result<Arc<Self>> {
        config.validate()?;
        std::fs::create_dir_all(config.covers_dir())
            .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
        import::clear(&config.imports_dir()).context("cannot remove old uploads")?;
        let db = Db::open(&config.database_path()).await?;
        let app = Arc::new(Self {
            auth: Auth::new(db.clone(), &config.key_path())?,
            jobs: Jobs::new(db.clone()),
            importing: tokio::sync::Mutex::default(),
            started_at: db::now_ms(),
            changes: broadcast::channel(256).0,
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

    fn progress_changed(&self, viewer: &Viewer, edition_id: &str, listening_session: Option<&str>) {
        // Fails only when no app is connected.
        let _ = self.changes.send(ProgressChanged {
            user_id: viewer.user_id.clone(),
            edition_id: edition_id.to_owned(),
            listening_session: listening_session.map(str::to_owned),
        });
    }

    fn changes(&self) -> broadcast::Receiver<ProgressChanged> {
        self.changes.subscribe()
    }

    pub fn router(self: &Arc<Self>) -> Router {
        web::with_client(api::router(self.clone()))
    }
}

pub fn openapi_json() -> String {
    api::openapi().to_pretty_json().unwrap_or_default()
}
