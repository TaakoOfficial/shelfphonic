use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, ensure};
use clap::{Args, ValueEnum};
use ipnet::IpNet;
use shelfphonic_media::launcher::Runner;
use shelfphonic_storage::{Outbound, S3Config, S3Storage};
use url::Url;

/// Every option is also an environment variable. See docs/configuration.
#[derive(Debug, Clone, Args)]
pub struct Config {
    /// Holds the database, covers, keys and cached files.
    #[arg(long, env = "SHELFPHONIC_DATA_DIR", default_value = "data", global = true)]
    pub data_dir: PathBuf,

    /// A PostgreSQL database to use in place of the SQLite file in the data folder, such as
    /// postgres://shelfphonic:password@db/shelfphonic. See docs/configuration.
    #[arg(long, env = "SHELFPHONIC_DATABASE_URL", hide_env_values = true, global = true)]
    pub database_url: Option<String>,

    /// Hours between verified database snapshots. Zero disables the schedule.
    #[arg(long, env = "SHELFPHONIC_BACKUP_INTERVAL_HOURS", default_value_t = 0, global = true)]
    pub backup_interval_hours: u32,

    /// Number of scheduled snapshots to keep in the data folder.
    #[arg(long, env = "SHELFPHONIC_BACKUP_KEEP", default_value_t = 7, global = true)]
    pub backup_keep: usize,

    /// An existing folder that gets an encrypted copy of each scheduled snapshot, such as a
    /// mounted network drive. Needs the recipient too.
    #[arg(long, env = "SHELFPHONIC_BACKUP_COPY_DIR", global = true)]
    pub backup_copy_dir: Option<String>,

    /// The age public key those copies are encrypted to, which starts with "age1". Also needed
    /// for the WebDAV folder that an administrator can set up.
    #[arg(long, env = "SHELFPHONIC_BACKUP_RECIPIENT", global = true)]
    pub backup_recipient: Option<String>,

    /// An S3 server, or one that speaks its protocol, that gets an encrypted copy of each
    /// scheduled snapshot. Needs the bucket, both keys and the recipient too.
    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_ENDPOINT", global = true)]
    pub backup_s3_endpoint: Option<String>,

    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_BUCKET", global = true)]
    pub backup_s3_bucket: Option<String>,

    /// The folder in the bucket that the copies go in.
    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_PREFIX", default_value = "", global = true)]
    pub backup_s3_prefix: String,

    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_REGION", default_value = "us-east-1", global = true)]
    pub backup_s3_region: String,

    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_ACCESS_KEY", hide_env_values = true, global = true)]
    pub backup_s3_access_key: Option<String>,

    #[arg(long, env = "SHELFPHONIC_BACKUP_S3_SECRET_KEY", hide_env_values = true, global = true)]
    pub backup_s3_secret_key: Option<String>,

    /// Whether old copies in the bucket are removed. Turn off for a key that may not delete,
    /// and let the bucket's own rules expire them.
    #[arg(
        long, env = "SHELFPHONIC_BACKUP_S3_PRUNE", default_value_t = true,
        action = clap::ArgAction::Set, global = true
    )]
    pub backup_s3_prune: bool,

    /// Address and port to listen on.
    #[arg(long, env = "SHELFPHONIC_LISTEN", default_value = "127.0.0.1:8484", global = true)]
    pub listen: SocketAddr,

    /// Proxies whose X-Forwarded-For and X-Forwarded-Proto headers are believed.
    #[arg(long, env = "SHELFPHONIC_TRUSTED_PROXIES", value_delimiter = ',', global = true)]
    pub trusted_proxies: Vec<IpNet>,

    /// When set, libraries may only use folders inside these.
    #[arg(long, env = "SHELFPHONIC_MEDIA_ROOTS", value_delimiter = ',', global = true)]
    pub media_roots: Vec<PathBuf>,

    /// Where audiobook tools write the files they make. Without it, a folder named `output`
    /// in the data folder. Nothing already there is written over.
    // Compose passes the variable empty when it isn't set, which clap's own path parser refuses.
    #[arg(long, env = "SHELFPHONIC_OUTPUT_DIR", global = true,
          value_parser = |v: &str| Ok::<_, std::convert::Infallible>(PathBuf::from(v)))]
    pub output_dir: Option<PathBuf>,

    /// The most bytes that the files the audiobook tools make may take in all. 0 is no limit.
    #[arg(long, env = "SHELFPHONIC_OUTPUT_MAX_BYTES", default_value_t = 0, global = true)]
    pub output_max_bytes: u64,

    /// When set, first-run setup asks for this value.
    #[arg(long, env = "SHELFPHONIC_SETUP_TOKEN", hide_env_values = true, global = true)]
    pub setup_token: Option<String>,

    /// When set, `/metrics` answers Prometheus requests that carry this value.
    #[arg(long, env = "SHELFPHONIC_METRICS_TOKEN", hide_env_values = true, global = true)]
    pub metrics_token: Option<String>,

    /// When set, the management API under `/management/v1` answers requests that carry this
    /// value. For whoever hosts the server; no account reaches it.
    #[arg(long, env = "SHELFPHONIC_MANAGEMENT_TOKEN", hide_env_values = true, global = true)]
    pub management_token: Option<String>,

    /// Days that the dashboard's record of traffic and failed requests is kept in the
    /// database. 0 keeps nothing there.
    #[arg(long, env = "SHELFPHONIC_HISTORY_DAYS", default_value_t = 7, global = true)]
    pub history_days: u32,

    /// A JSON file naming the streaming nodes that may send audio for this server. See
    /// docs/configuration.
    #[arg(long, env = "SHELFPHONIC_NODES", global = true,
          value_parser = |v: &str| Ok::<_, std::convert::Infallible>(PathBuf::from(v)))]
    pub nodes: Option<PathBuf>,

    /// Seconds that a node's signed address for a file may be followed.
    #[arg(long, env = "SHELFPHONIC_NODE_URL_SECONDS", default_value_t = 600, global = true)]
    pub node_url_seconds: u64,

    /// Lets Audiobookshelf apps connect.
    #[arg(
        long, env = "SHELFPHONIC_APP_API", default_value_t = true, action = clap::ArgAction::Set, global = true
    )]
    pub app_api: bool,

    /// Administrators can't administer until their account has two-step sign-in, or they
    /// signed in with a passkey.
    #[arg(
        long, env = "SHELFPHONIC_REQUIRE_ADMIN_TWO_FACTOR", default_value_t = false,
        action = clap::ArgAction::Set, global = true
    )]
    pub require_admin_two_factor: bool,

    /// Private addresses that storage servers may be at, such as 192.168.1.10 or
    /// 10.0.0.0/8. Public addresses are always allowed.
    #[arg(long, env = "SHELFPHONIC_OUTBOUND_ALLOW", value_delimiter = ',', global = true)]
    pub outbound_allow: Vec<String>,

    /// The address people open in their browser, such as https://books.example.com. Needed
    /// for passkeys and for signing in with an OpenID Connect provider.
    #[arg(long, env = "SHELFPHONIC_PUBLIC_URL", global = true)]
    pub public_url: Option<String>,

    /// Private addresses that the OpenID Connect provider may be at. Public addresses are
    /// reached without being listed, over https. Plain http only reaches listed ones.
    #[arg(long, env = "SHELFPHONIC_OIDC_ALLOW", value_delimiter = ',', global = true)]
    pub oidc_allow: Vec<String>,

    /// Private addresses that webhooks may be sent to. Public addresses are reached without
    /// being listed, over https. Plain http only reaches listed ones.
    #[arg(long, env = "SHELFPHONIC_WEBHOOK_ALLOW", value_delimiter = ',', global = true)]
    pub webhook_allow: Vec<String>,

    /// Private addresses that plugins may be at. Public addresses are reached without being
    /// listed, over https. Plain http only reaches listed ones.
    #[arg(long, env = "SHELFPHONIC_PLUGIN_ALLOW", value_delimiter = ',', global = true)]
    pub plugin_allow: Vec<String>,

    /// Private addresses that the outgoing mail server may be at. Public addresses are
    /// reached without being listed, with TLS. Sending without TLS only reaches listed ones.
    #[arg(long, env = "SHELFPHONIC_SMTP_ALLOW", value_delimiter = ',', global = true)]
    pub smtp_allow: Vec<String>,

    /// Where details of books are looked up, once an administrator has turned that on.
    /// Changed only to use a stand-in for testing.
    #[arg(
        long,
        env = "SHELFPHONIC_OPENLIBRARY_URL",
        default_value = "https://openlibrary.org",
        global = true
    )]
    pub openlibrary_url: String,

    /// Where the covers for those details come from.
    #[arg(
        long,
        env = "SHELFPHONIC_OPENLIBRARY_COVERS_URL",
        default_value = "https://covers.openlibrary.org",
        global = true
    )]
    pub openlibrary_covers_url: String,

    /// The German National Library's search service, asked once an administrator has turned
    /// it on. Changed only to use a stand-in for testing.
    #[arg(
        long,
        env = "SHELFPHONIC_DNB_URL",
        default_value = "https://services.dnb.de/sru/dnb",
        global = true
    )]
    pub dnb_url: String,

    /// The Library of Congress catalogue's search service, likewise.
    #[arg(long, env = "SHELFPHONIC_LOC_URL", default_value = "https://lx2.loc.gov/sru/lcdb", global = true)]
    pub loc_url: String,

    /// The Project Gutenberg mirror that books and the catalogue are fetched from, once an
    /// administrator has turned that source on. Its main site does not allow automated use.
    #[arg(
        long,
        env = "SHELFPHONIC_GUTENBERG_MIRROR_URL",
        default_value = "https://gutenberg.pglaf.org",
        global = true
    )]
    pub gutenberg_mirror_url: String,

    /// Where Standard Ebooks is. Changed only to use a stand-in for testing.
    #[arg(
        long,
        env = "SHELFPHONIC_STANDARD_EBOOKS_URL",
        default_value = "https://standardebooks.org",
        global = true
    )]
    pub standard_ebooks_url: String,

    /// Where the LibriVox catalogue is. Changed only to use a stand-in for testing.
    #[arg(long, env = "SHELFPHONIC_LIBRIVOX_URL", default_value = "https://librivox.org", global = true)]
    pub librivox_url: String,

    /// Megabytes that one book added from a free source may take.
    #[arg(long, env = "SHELFPHONIC_CONTENT_MAX_BOOK_MB", default_value_t = 4096, global = true)]
    pub content_max_book_mb: u64,

    /// Megabytes of local copies to keep of files that are in a bucket.
    #[arg(long, env = "SHELFPHONIC_CACHE_MB", default_value_t = 10240, global = true)]
    pub cache_mb: u64,

    /// Private addresses that podcast feeds and their files may be at. Public addresses are
    /// always allowed. Kept apart from the addresses of storage servers, because a feed
    /// decides by itself where the server is sent.
    #[arg(long, env = "SHELFPHONIC_PODCAST_ALLOW", value_delimiter = ',', global = true)]
    pub podcast_allow: Vec<String>,

    /// Megabytes that downloaded podcast episodes may take in all.
    #[arg(long, env = "SHELFPHONIC_PODCAST_MAX_MB", default_value_t = 10240, global = true)]
    pub podcast_max_mb: u64,

    /// Megabytes that one podcast episode may take.
    #[arg(long, env = "SHELFPHONIC_PODCAST_MAX_EPISODE_MB", default_value_t = 500, global = true)]
    pub podcast_max_episode_mb: u64,

    /// Minutes between readings of each podcast feed. 0 turns scheduled reading off.
    #[arg(long, env = "SHELFPHONIC_PODCAST_REFRESH_MINUTES", default_value_t = 60, global = true)]
    pub podcast_refresh_minutes: u64,

    /// How many books are read at once during a scan.
    #[arg(long, env = "SHELFPHONIC_SCAN_WORKERS", default_value_t = 2, global = true)]
    pub scan_workers: usize,

    /// How many listeners can have audio converted at once. 0 turns conversion off.
    #[arg(long, env = "SHELFPHONIC_MAX_TRANSCODES", default_value_t = 4, global = true)]
    pub max_transcodes: usize,

    /// Seconds a library folder must be quiet after a change before it is scanned. 0 turns
    /// watching off.
    #[arg(long, env = "SHELFPHONIC_WATCH_DELAY", default_value_t = 30, global = true)]
    pub watch_delay: u64,

    #[arg(long, env = "SHELFPHONIC_FFPROBE", default_value = "ffprobe", global = true)]
    pub ffprobe: String,

    #[arg(long, env = "SHELFPHONIC_FFMPEG", default_value = "ffmpeg", global = true)]
    pub ffmpeg: String,

    /// Poppler's pdftoppm, which draws a cover for a PDF book that has none. Without it such
    /// books have no cover.
    #[arg(long, env = "SHELFPHONIC_PDFTOPPM", default_value = "pdftoppm", global = true)]
    pub pdftoppm: String,

    /// Shuts FFmpeg and FFprobe off from other files, the network and new processes, where
    /// the system can (Linux). Turn off only if an unusual FFmpeg install won't start.
    #[arg(
        long, env = "SHELFPHONIC_TOOL_SANDBOX", default_value_t = true, action = clap::ArgAction::Set,
        global = true
    )]
    pub tool_sandbox: bool,

    /// The program that limits FFmpeg and FFprobe on Unix. Set by `main`, not by a user.
    #[arg(skip)]
    pub tool_runner: Option<Runner>,

    /// For example `info`, or `shelfphonic_server=debug`.
    #[arg(long, env = "SHELFPHONIC_LOG", default_value = "info", global = true)]
    pub log: String,

    #[arg(long, env = "SHELFPHONIC_LOG_FORMAT", value_enum, default_value_t = LogFormat::Text, global = true)]
    pub log_format: LogFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogFormat {
    Text,
    Json,
}

impl Config {
    /// Either kind of public key that `age-keygen` makes: the quantum-resistant one, which
    /// starts with "age1pq1", or the older short one.
    pub(crate) fn backup_recipient(&self) -> anyhow::Result<Box<dyn age::Recipient + Send>> {
        let text = self.backup_recipient.as_deref().context("no backup recipient is set")?.trim();
        if let Ok(key) = text.parse::<age::pq::Recipient>() {
            return Ok(Box::new(key));
        }
        // The older kind is marked deprecated to steer new keys, but keys in use still work.
        #[allow(deprecated)]
        if let Ok(key) = text.parse::<age::x25519::Recipient>() {
            return Ok(Box::new(key));
        }
        // The value is not repeated: someone may have pasted the private key.
        anyhow::bail!("SHELFPHONIC_BACKUP_RECIPIENT must be an age public key starting with \"age1\"")
    }

    /// Where copies are uploaded to, if anywhere.
    pub(crate) fn backup_bucket(&self) -> anyhow::Result<Option<S3Storage>> {
        let (Some(endpoint), Some(bucket), Some(access_key), Some(secret_key)) = (
            &self.backup_s3_endpoint,
            &self.backup_s3_bucket,
            &self.backup_s3_access_key,
            &self.backup_s3_secret_key,
        ) else {
            return Ok(None);
        };
        let settings = S3Config {
            endpoint: endpoint.clone(),
            region: self.backup_s3_region.clone(),
            bucket: bucket.clone(),
            prefix: self.backup_s3_prefix.clone(),
            access_key: access_key.clone(),
            secret_key: secret_key.clone(),
        };
        // The same rules as for a library's bucket.
        let outbound = Outbound::new(self.outbound_networks()?);
        Ok(Some(S3Storage::new(&settings, &outbound).context("SHELFPHONIC_BACKUP_S3 settings")?))
    }

    pub fn validate(&mut self) -> anyhow::Result<()> {
        ensure!(self.backup_interval_hours <= 8760, "SHELFPHONIC_BACKUP_INTERVAL_HOURS must be 0 to 8760");
        ensure!((1..=365).contains(&self.backup_keep), "SHELFPHONIC_BACKUP_KEEP must be 1 to 365");
        // Compose passes a variable that isn't set as an empty one.
        self.database_url.take_if(|v| v.is_empty());
        if let Some(url) = &self.database_url {
            // Not repeated in the message: it may hold the password.
            ensure!(
                url.starts_with("postgres://") || url.starts_with("postgresql://"),
                "SHELFPHONIC_DATABASE_URL must start with postgres://"
            );
        }
        self.backup_copy_dir.take_if(|v| v.is_empty());
        self.backup_recipient.take_if(|v| v.is_empty());
        self.backup_s3_endpoint.take_if(|v| v.is_empty());
        self.backup_s3_bucket.take_if(|v| v.is_empty());
        self.backup_s3_access_key.take_if(|v| v.is_empty());
        self.backup_s3_secret_key.take_if(|v| v.is_empty());
        if self.backup_s3_region.is_empty() {
            self.backup_s3_region = "us-east-1".into();
        }
        let s3 = [
            &self.backup_s3_endpoint,
            &self.backup_s3_bucket,
            &self.backup_s3_access_key,
            &self.backup_s3_secret_key,
        ];
        let s3_set = s3.iter().filter(|v| v.is_some()).count();
        ensure!(
            s3_set == 0 || s3_set == s3.len(),
            "SHELFPHONIC_BACKUP_S3_ENDPOINT, _BUCKET, _ACCESS_KEY and _SECRET_KEY go together"
        );
        let copies = self.backup_copy_dir.is_some() || s3_set > 0;
        ensure!(
            !copies || self.backup_recipient.is_some(),
            "copies in a folder or a bucket need SHELFPHONIC_BACKUP_RECIPIENT"
        );
        // A recipient by itself is enough for the WebDAV folder set up in the web interface.
        if copies || self.backup_recipient.is_some() {
            ensure!(
                self.backup_interval_hours > 0,
                "backup copies need SHELFPHONIC_BACKUP_INTERVAL_HOURS to be set"
            );
            self.backup_recipient()?;
            self.backup_bucket()?;
        }
        ensure!((1..=32).contains(&self.scan_workers), "SHELFPHONIC_SCAN_WORKERS must be between 1 and 32");
        ensure!(self.max_transcodes <= 64, "SHELFPHONIC_MAX_TRANSCODES must be 64 or less");
        ensure!(self.history_days <= 90, "SHELFPHONIC_HISTORY_DAYS must be 90 or less");
        ensure!(self.watch_delay <= 3600, "SHELFPHONIC_WATCH_DELAY must be 3600 or less");
        self.outbound_networks()?;
        self.podcast_networks()?;
        self.oidc_networks()?;
        self.webhook_networks()?;
        self.plugin_networks()?;
        self.smtp_networks()?;
        self.public_url = self.public_url.take().map(|u| u.trim().to_owned()).filter(|u| !u.is_empty());
        if self.public_url.is_some() {
            ensure!(
                self.public_address().is_some(),
                "SHELFPHONIC_PUBLIC_URL must be an address such as https://books.example.com, \
                 with no path, user name or query"
            );
        }
        ensure!(
            self.podcast_refresh_minutes == 0 || (5..=10080).contains(&self.podcast_refresh_minutes),
            "SHELFPHONIC_PODCAST_REFRESH_MINUTES must be 0, or between 5 and 10080"
        );
        self.output_dir.take_if(|v| v.as_os_str().is_empty());
        self.nodes.take_if(|v| v.as_os_str().is_empty());
        ensure!(
            (5..=86_400).contains(&self.node_url_seconds),
            "SHELFPHONIC_NODE_URL_SECONDS must be 5 to 86400"
        );
        crate::nodes::check(self)?;
        self.setup_token = self.setup_token.take().filter(|t| !t.is_empty());
        self.metrics_token = self.metrics_token.take().filter(|t| !t.is_empty());
        ensure!(
            self.metrics_token.as_ref().is_none_or(|t| t.len() >= 16),
            "SHELFPHONIC_METRICS_TOKEN must be at least 16 characters"
        );
        self.management_token = self.management_token.take().filter(|t| !t.is_empty());
        ensure!(
            self.management_token.as_ref().is_none_or(|t| t.len() >= 32),
            "SHELFPHONIC_MANAGEMENT_TOKEN must be at least 32 characters"
        );
        self.media_roots.retain(|r| !r.as_os_str().is_empty());
        for root in &mut self.media_roots {
            *root = dunce::canonicalize(&root)
                .with_context(|| format!("SHELFPHONIC_MEDIA_ROOTS: cannot open {}", root.display()))?;
        }
        Ok(())
    }

    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("shelfphonic.db")
    }

    /// Read from text so that an empty value, as Compose files pass on, means none.
    pub fn outbound_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_OUTBOUND_ALLOW", &self.outbound_allow)
    }

    pub fn podcast_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_PODCAST_ALLOW", &self.podcast_allow)
    }

    pub fn webhook_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_WEBHOOK_ALLOW", &self.webhook_allow)
    }

    pub fn plugin_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_PLUGIN_ALLOW", &self.plugin_allow)
    }

    pub fn smtp_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_SMTP_ALLOW", &self.smtp_allow)
    }

    pub fn oidc_networks(&self) -> anyhow::Result<Vec<IpNet>> {
        networks("SHELFPHONIC_OIDC_ALLOW", &self.oidc_allow)
    }

    /// The configured public address, if it is one the app can be served from.
    pub fn public_address(&self) -> Option<Url> {
        let url = Url::parse(self.public_url.as_deref()?).ok()?;
        let plain = matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.path() == "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        plain.then_some(url)
    }

    /// Catalogues kept from sources of free books. Safe to delete at any time.
    pub fn content_dir(&self) -> PathBuf {
        self.data_dir.join("content")
    }

    /// Where FFmpeg and FFprobe run. Kept empty.
    pub fn tool_dir(&self) -> PathBuf {
        self.data_dir.join("tool-work")
    }

    /// Where audiobook tools put what they make.
    pub fn output_root(&self) -> PathBuf {
        self.output_dir.clone().unwrap_or_else(|| self.data_dir.join("output"))
    }

    /// Downloaded podcast episodes.
    pub fn podcasts_dir(&self) -> PathBuf {
        self.data_dir.join("podcasts")
    }

    pub fn covers_dir(&self) -> PathBuf {
        self.data_dir.join("covers")
    }

    /// Uploaded backups of other servers, for as long as it takes to import them.
    pub fn imports_dir(&self) -> PathBuf {
        self.data_dir.join("imports")
    }

    pub fn key_path(&self) -> PathBuf {
        self.data_dir.join("signing.key")
    }

    /// Encrypts the keys to remote storage. Without it they must be entered again.
    pub fn secrets_key_path(&self) -> PathBuf {
        self.data_dir.join("secrets.key")
    }

    /// Local copies of remote files. Safe to delete at any time.
    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }
}

fn networks(name: &str, entries: &[String]) -> anyhow::Result<Vec<IpNet>> {
    entries
        .iter()
        .map(|entry| entry.trim())
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            entry
                .parse()
                .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                .with_context(|| format!("{name}: {entry} is not an address or a network"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::Config;

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        config: Config,
    }

    #[test]
    fn an_empty_output_folder_is_the_same_as_none() {
        let mut config = Command::try_parse_from(["shelfphonic", "--output-dir", ""]).unwrap().config;
        config.validate().unwrap();
        assert_eq!(config.output_dir, None);
    }
}
