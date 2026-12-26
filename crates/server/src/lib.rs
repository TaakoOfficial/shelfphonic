//! The Shelfphonic server. See docs/architecture for how the modules fit together.

mod abs;
mod annotations;
mod api;
mod archive;
mod audiobook;
mod audit;
pub mod auth;
mod backups;
mod bookmarks;
pub mod catalog;
pub mod config;
mod content;
mod dashboard;
pub mod db;
mod delivery;
mod email;
mod ereaders;
pub mod error;
mod fonts;
mod format;
mod goals;
mod home;
mod import;
mod instance;
pub mod jobs;
mod koreader;
mod listening;
mod lists;
mod matching;
mod metadata;
mod metrics;
mod moves;
pub mod nodes;
mod opds;
mod plugins;
mod podcasts;
mod progress;
mod ratings;
mod reading;
mod reading_time;
mod relay;
mod remote;
mod requests;
pub mod scanner;
mod secrets;
mod smart;
mod statistics;
mod streams;
mod tap;
mod transcode;
mod watch;
mod web;
mod webhooks;

use std::sync::Arc;

use anyhow::Context;
use axum::Router;
use shelfphonic_media::audio::AudioTools;
use shelfphonic_media::launcher::Launcher;
use shelfphonic_media::pdf_cover;
use shelfphonic_storage::Outbound;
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
    instance: instance::Instance,
    /// Streaming nodes, if any are configured.
    nodes: nodes::Nodes,
    storage: remote::Remotes,
    lookup: metadata::Lookup,
    matching: matching::Matching,
    /// Held while an import runs, so that there is only one.
    importing: tokio::sync::Mutex<()>,
    started_at: i64,
    metrics: metrics::Metrics,
    dashboard: dashboard::Dashboard,
    backups: backups::Status,
    changes: broadcast::Sender<Change>,
    /// One place for each conversion that may run.
    transcodes: Arc<tokio::sync::Semaphore>,
    /// Who is waiting for a converted segment.
    converting: transcode::Waiting,
    /// One place for each whole book that may be sent as an archive.
    archiving: Arc<tokio::sync::Semaphore>,
    /// Held while part of a book is unpacked and sent, which takes memory.
    reading: Arc<tokio::sync::Semaphore>,
    podcasts: podcasts::Podcasts,
    koreader: koreader::Sync,
    streams: streams::Streams,
    content: content::Content,
    webhooks: webhooks::Webhooks,
    plugins: Arc<plugins::Plugins>,
    mail: email::Mailer,
    /// Held for reading while something is being sent, so that a shutdown can wait for it.
    sending: Arc<tokio::sync::RwLock<()>>,
    /// One place for each password recovery being worked on.
    recovering: Arc<tokio::sync::Semaphore>,
    /// Who has asked for a link lately.
    recoveries: auth::Limiter,
}

/// Something that open apps want to hear about.
#[derive(Debug, Clone)]
enum Change {
    /// Someone's position moved.
    Progress { user_id: String, edition_id: String, listening_session: Option<String> },
    /// Someone's position in a podcast episode moved.
    Episode { user_id: String, episode_id: String, listening_session: Option<String> },
    /// Someone read further in an ebook or comic.
    Reading { user_id: String, edition_id: String },
    /// Someone's bookmarks changed.
    Bookmarks { user_id: String },
    /// A collection or a playlist, as it is now, or as it was when it was deleted.
    List { event: ListEvent, list: Arc<lists::List> },
}

#[derive(Debug, Clone, Copy)]
enum ListEvent {
    Added,
    Updated,
    Removed,
}

impl App {
    /// Opens the data directory and starts the job worker.
    pub async fn start(mut config: Config) -> anyhow::Result<Arc<Self>> {
        config.validate()?;
        std::fs::create_dir_all(config.covers_dir())
            .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
        std::fs::create_dir_all(config.tool_dir())
            .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
        // Made here only inside the data folder. A folder an administrator named is theirs.
        if config.output_dir.is_none() {
            std::fs::create_dir_all(config.output_root())
                .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
        }
        import::clear(&config.imports_dir()).context("cannot remove old uploads")?;
        let db = Db::connect(&config).await?;
        let plugins = Arc::new(plugins::Plugins::new(&config, db.clone())?);
        let instance = instance::Instance::load(db.clone()).await?;
        let app = Arc::new(Self {
            instance,
            nodes: nodes::Nodes::new(&config)?,
            auth: Auth::new(db.clone(), &config.key_path(), &config.secrets_key_path())?
                .serving(config.public_address(), Outbound::new(config.oidc_networks()?))
                .requiring_admin_two_factor(config.require_admin_two_factor),
            jobs: Jobs::new(db.clone()),
            storage: remote::Remotes::new(&config, plugins.clone())?,
            lookup: metadata::Lookup::new(&config)?,
            matching: matching::Matching::default(),
            importing: tokio::sync::Mutex::default(),
            started_at: db::now_ms(),
            metrics: metrics::Metrics::default(),
            dashboard: dashboard::Dashboard::default(),
            backups: backups::Status::default(),
            changes: broadcast::channel(256).0,
            transcodes: Arc::new(tokio::sync::Semaphore::new(config.max_transcodes)),
            converting: transcode::Waiting::default(),
            archiving: Arc::new(tokio::sync::Semaphore::new(archive::AT_ONCE)),
            reading: Arc::new(tokio::sync::Semaphore::new(8)),
            podcasts: podcasts::Podcasts::new(&config)?,
            koreader: koreader::Sync::default(),
            streams: streams::Streams::default(),
            content: content::Content::new(&config, plugins.clone())?,
            webhooks: webhooks::Webhooks::new(&config, db.clone(), plugins.clone())?,
            plugins,
            mail: email::Mailer::new(&config, db.clone())?,
            sending: Arc::default(),
            recovering: Arc::new(tokio::sync::Semaphore::new(8)),
            recoveries: auth::Limiter::default(),
            config,
            db,
        });
        tokio::spawn(webhooks::work(Arc::downgrade(&app)));
        tokio::spawn(plugins::schedule(Arc::downgrade(&app)));
        tokio::spawn(plugins::work(Arc::downgrade(&app)));
        ereaders::recover(&app).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        email::start(&app);
        let recovered = app.jobs.recover().await?;
        if recovered > 0 {
            tracing::info!(recovered, "continuing jobs interrupted by the last shutdown");
        }
        tokio::spawn(jobs::work(Arc::downgrade(&app)));
        tokio::spawn(dashboard::work(Arc::downgrade(&app)));
        tokio::spawn(count_transfer(Arc::downgrade(&app)));
        app.jobs.audio.recover(&app).await?;
        tokio::spawn(audiobook::jobs::work(Arc::downgrade(&app)));
        if app.config.backup_interval_hours > 0 {
            tokio::spawn(backups::work(Arc::downgrade(&app)));
        }
        tokio::spawn(podcasts::refresh_work(Arc::downgrade(&app)));
        tokio::spawn(podcasts::download_work(Arc::downgrade(&app)));
        tokio::spawn(koreader::work(Arc::downgrade(&app)));
        tokio::spawn(content::download_work(Arc::downgrade(&app)));
        tokio::spawn(matching::work(Arc::downgrade(&app)));
        if let Some(applied) = app.audio_tools().launcher.report().await {
            tracing::info!(sandbox = applied, "FFmpeg and FFprobe are limited");
        }
        if !pdf_cover::available(&app.audio_tools().launcher, &app.config.pdftoppm) {
            tracing::info!(
                "PDF books without a cover will have none: install Poppler's pdftoppm or set \
                 SHELFPHONIC_PDFTOPPM"
            );
        }
        if app.config.watch_delay > 0 {
            tokio::spawn(watch::run(Arc::downgrade(&app)));
        }
        Ok(app)
    }

    /// Waits a while for mail and webhooks that are on their way, so that they are not sent
    /// again by the next run. Call once the jobs are shut down, which stops new ones.
    pub async fn finish_sending(&self) {
        if tokio::time::timeout(std::time::Duration::from_secs(8), self.sending.write()).await.is_err() {
            tracing::warn!("something was still being sent; it may be sent again");
        }
    }

    /// Writes down what is only held in memory. Call before closing the database.
    pub async fn save_counts(&self) {
        if let Err(error) = self.instance.flush().await {
            tracing::warn!(%error, "could not record the data sent");
        }
    }

    fn audio_tools(&self) -> AudioTools {
        let config = &self.config;
        // Absolute, because the tools are started from inside it.
        let dir = std::path::absolute(config.tool_dir()).unwrap_or_else(|_| config.tool_dir());
        AudioTools {
            ffprobe: config.ffprobe.clone(),
            ffmpeg: config.ffmpeg.clone(),
            launcher: Launcher::new(dir, config.tool_runner.clone(), config.tool_sandbox),
        }
    }

    fn progress_changed(&self, viewer: &Viewer, edition_id: &str, listening_session: Option<&str>) {
        self.announce(Change::Progress {
            user_id: viewer.user_id.clone(),
            edition_id: edition_id.to_owned(),
            listening_session: listening_session.map(str::to_owned),
        });
    }

    fn episode_changed(&self, viewer: &Viewer, episode_id: &str, listening_session: Option<&str>) {
        self.announce(Change::Episode {
            user_id: viewer.user_id.clone(),
            episode_id: episode_id.to_owned(),
            listening_session: listening_session.map(str::to_owned),
        });
    }

    fn reading_changed(&self, viewer: &Viewer, edition_id: &str) {
        self.announce(Change::Reading { user_id: viewer.user_id.clone(), edition_id: edition_id.to_owned() });
    }

    fn bookmarks_changed(&self, viewer: &Viewer) {
        self.announce(Change::Bookmarks { user_id: viewer.user_id.clone() });
    }

    fn list_changed(&self, event: ListEvent, list: &lists::List) {
        self.announce(Change::List { event, list: Arc::new(list.clone()) });
    }

    fn announce(&self, change: Change) {
        // Fails only when no app is connected.
        let _ = self.changes.send(change);
    }

    fn changes(&self) -> broadcast::Receiver<Change> {
        self.changes.subscribe()
    }

    pub fn router(self: &Arc<Self>) -> Router {
        metrics::counted(self.clone(), web::with_client(api::router(self.clone()), self.nodes.origins()))
    }
}

/// How often the month's transfer is written down.
const TRANSFER_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

async fn count_transfer(app: std::sync::Weak<App>) {
    loop {
        tokio::time::sleep(TRANSFER_EVERY).await;
        let Some(app) = app.upgrade() else { return };
        app.save_counts().await;
    }
}

pub fn openapi_json() -> String {
    api::openapi().to_pretty_json().unwrap_or_default()
}
