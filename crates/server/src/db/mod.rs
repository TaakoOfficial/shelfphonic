//! Connections, migrations, backup and restore, on SQLite or PostgreSQL.

mod copy;
mod postgres;
mod query;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail, ensure};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

pub use postgres::restore as restore_postgres;
pub use query::{
    Conn, Executor, Json, Pool, QueryBuilder, Row, Transaction, either, query, query_as, query_scalar,
};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct Db {
    /// Read-only connections.
    pub read: Pool,
    /// One writer at a time: SQLite's single connection, or on PostgreSQL the writer lock.
    pub write: Pool,
    /// The data folder, for copies of a PostgreSQL database.
    data: Option<PathBuf>,
}

fn options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
}

impl Db {
    /// Opens the database that `config` names.
    pub async fn connect(config: &crate::config::Config) -> anyhow::Result<Self> {
        match config.database_url.as_deref() {
            Some(url) => postgres::open(url, &config.data_dir).await,
            None => Self::open(&config.database_path()).await,
        }
    }

    /// Opens the SQLite database, creating and migrating it as needed. An existing database is
    /// copied aside before any migration changes it.
    pub async fn open(path: &Path) -> anyhow::Result<Self> {
        let existed = path.exists();
        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options(path).create_if_missing(true).pragma("cache_size", "-16000"))
            .await
            .with_context(|| format!("cannot open the database at {}", path.display()))?;
        if existed {
            let applied = applied_migrations(&write).await?;
            let latest = latest();
            ensure!(applied <= latest, NEWER);
            if applied > 0 && applied < latest {
                let copy = path.with_extension(format!("before-migration-{latest}.db"));
                if !copy.exists() {
                    backup_from(&write, &copy).await?;
                    tracing::info!(copy = %copy.display(), "saved the database before migrating");
                }
            }
        }
        MIGRATOR.run(&write).await.context("database migration failed")?;
        // Every reader has its own cache, so these stay small. The system caches the file too.
        let read = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options(path).read_only(true).pragma("cache_size", "-4000"))
            .await?;
        Ok(Self { read: Pool::Sqlite(read), write: Pool::Sqlite(write), data: None })
    }

    pub fn is_postgres(&self) -> bool {
        self.write.is_postgres()
    }

    /// Writes a verified SQLite copy of the database, whichever kind it is.
    pub async fn backup(&self, target: &Path) -> anyhow::Result<()> {
        match &self.read {
            Pool::Sqlite(pool) => backup_from(pool, target).await,
            Pool::Postgres(_) | Pool::PostgresWriter(_) => postgres::backup(&self.read, target).await,
        }
    }

    /// Looks for damage in a PostgreSQL database, which has nothing like SQLite's integrity
    /// check: copies every row out, which reads them all, and checks the copy.
    pub async fn check_live(&self) -> anyhow::Result<()> {
        let data = self.data.as_deref().context("only a PostgreSQL database is checked this way")?;
        let dir = tempfile::tempdir_in(data)?;
        self.backup(&dir.path().join("check.db")).await
    }

    /// How many bytes the database takes: SQLite's file at `path`, or what PostgreSQL says.
    pub async fn size(&self, path: &Path) -> anyhow::Result<u64> {
        if !self.is_postgres() {
            return Ok(tokio::fs::metadata(path).await?.len());
        }
        let bytes: i64 =
            query_scalar("SELECT pg_database_size(current_database())").fetch_one(&self.read).await?;
        Ok(u64::try_from(bytes)?)
    }

    /// Refreshes planner statistics; cheap when little has changed.
    pub async fn optimize(&self) -> sqlx::Result<()> {
        // PostgreSQL does this by itself.
        if self.is_postgres() {
            return Ok(());
        }
        query("PRAGMA optimize").execute(&self.write).await.map(drop)
    }

    pub async fn close(&self) {
        self.read.close().await;
        self.write.close().await;
    }
}

const NEWER: &str = "this database was written by a newer version of Shelfphonic; \
                     upgrade the server or restore an older backup";

/// The schema version this server works with.
fn latest() -> i64 {
    MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0)
}

async fn applied_migrations(pool: &SqlitePool) -> sqlx::Result<i64> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = '_sqlx_migrations')")
            .fetch_one(pool)
            .await?;
    if !exists {
        return Ok(0);
    }
    sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations").fetch_one(pool).await
}

async fn backup_from(pool: &SqlitePool, target: &Path) -> anyhow::Result<()> {
    publish(target, async |pending: PathBuf| {
        let name = pending.to_str().context("the backup path is not valid UTF-8")?;
        // VACUUM INTO takes a consistent snapshot while the server keeps running.
        sqlx::query("VACUUM INTO ?").bind(name).execute(pool).await?;
        Ok(())
    })
    .await
}

/// Lets `write` fill an empty file, checks it, and only then gives it its name.
async fn publish(
    target: &Path,
    write: impl AsyncFnOnce(PathBuf) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    ensure!(!tokio::fs::try_exists(target).await?, "{} already exists", target.display());
    // Write beside the destination, so an interrupted copy never takes the final name.
    let parent = target.parent().context("expected a backup file name")?.to_owned();
    let pending = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new().prefix(".shelfphonic-backup-").tempfile_in(parent)
    })
    .await??
    .into_temp_path();
    write(pending.to_path_buf()).await?;
    check(&pending).await.context("backup verification failed")?;
    let target = target.to_owned();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        std::fs::OpenOptions::new().write(true).open(&pending)?.sync_all()?;
        pending.persist_noclobber(target)?;
        Ok(())
    })
    .await?
}

/// Fails unless the file is an intact Shelfphonic database this version can open.
pub async fn check(path: &Path) -> anyhow::Result<()> {
    ensure!(path.is_file(), "{} does not exist", path.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path).read_only(true))
        .await
        .context("not a readable database")?;
    let result = check_pool(&pool).await;
    pool.close().await;
    result
}

async fn check_pool(pool: &SqlitePool) -> anyhow::Result<()> {
    let problems: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check").fetch_all(pool).await?;
    if problems != ["ok"] {
        bail!("integrity check failed: {}", problems.join("; "));
    }
    let broken = sqlx::query("PRAGMA foreign_key_check").fetch_all(pool).await?;
    ensure!(broken.is_empty(), "{} rows point at records that do not exist", broken.len());
    let applied = applied_migrations(pool).await?;
    ensure!(applied > 0, "this is not a Shelfphonic database");
    ensure!(applied <= latest(), "this database was written by a newer version of Shelfphonic");
    Ok(())
}

/// Replaces the database with a verified backup, keeping the old one beside it. The
/// server must be stopped.
pub async fn restore(backup: &Path, database: &Path) -> anyhow::Result<()> {
    check(backup).await.context("the backup was not restored")?;
    if let Some(parent) = database.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let incoming = database.with_extension("restoring");
    std::fs::copy(backup, &incoming)?;
    if database.exists() {
        // Taking an exclusive lock proves no server is using it, and folds in the WAL.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options(database).busy_timeout(Duration::from_secs(1)))
            .await?;
        let mode: sqlx::Result<String> =
            sqlx::query_scalar("PRAGMA journal_mode = DELETE").fetch_one(&pool).await;
        pool.close().await;
        if !mode.is_ok_and(|m| m.eq_ignore_ascii_case("delete")) {
            std::fs::remove_file(&incoming)?;
            bail!("the database is in use; stop the server first");
        }
        let aside = database.with_extension(format!("replaced-{}.db", now_ms()));
        std::fs::rename(database, &aside)?;
        tracing::info!(path = %aside.display(), "kept the previous database");
    }
    std::fs::rename(&incoming, database)?;
    Ok(())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Time-ordered, so new rows land at the end of an index.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upgrading_keeps_existing_reading_places_and_a_pre_upgrade_copy() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shelfphonic.db");
        let old = SqlitePool::connect_with(options(&path).create_if_missing(true)).await?;
        MIGRATOR.run_to(19, &old).await?;
        sqlx::raw_sql(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
                 VALUES ('u', 'reader', '', 'user', 1, 1);
             INSERT INTO libraries (id, name, created_at, updated_at) VALUES ('l', 'Books', 1, 1);
             INSERT INTO storage_locations (id, library_id, provider, path, created_at)
                 VALUES ('s', 'l', 'local', '/books', 1);
             INSERT INTO works (id, library_id, title, sort_title, created_at, updated_at)
                 VALUES ('w', 'l', 'Tides', 'Tides', 1, 1);
             INSERT INTO editions (id, work_id, location_id, root_path, kind, size, fingerprint, created_at, updated_at)
                 VALUES ('e', 'w', 's', 'Tides.pdf', 'ebook', 100, 'abc', 1, 1);
             INSERT INTO reading (user_id, edition_id, location, fraction, finished, updated_at, started_at)
                 VALUES ('u', 'e', '7', 0.35, 0, 123, 100);",
        )
        .execute(&old)
        .await?;
        old.close().await;

        let db = Db::open(&path).await?;
        let row: (String, f64, i64, Option<String>) =
            query_as("SELECT location, fraction, updated_at, app_location FROM reading")
                .fetch_one(&db.read)
                .await?;
        assert_eq!(row, ("7".to_owned(), 0.35, 123, None));
        let Pool::Sqlite(read) = &db.read else { bail!("opened from a file") };
        let version = applied_migrations(read).await?;
        db.close().await;

        let backup = path.with_extension(format!("before-migration-{version}.db"));
        check(&backup).await?;
        // Leave the snapshot's journal mode alone, as the integrity check does.
        let saved =
            SqlitePool::connect_with(SqliteConnectOptions::new().filename(&backup).read_only(true)).await?;
        assert_eq!(applied_migrations(&saved).await?, 19);
        saved.close().await;
        Ok(())
    }

    /// A lookup of many books from before there was more than one source, with a book still
    /// to go and Open Library's rest being sat out.
    const UNFINISHED_LOOKUP: &str =
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES ('u', 'reader', '', 'user', 1, 1);
         INSERT INTO libraries (id, name, created_at, updated_at) VALUES ('l', 'Books', 1, 1);
         INSERT INTO works (id, library_id, title, sort_title, created_at, updated_at)
             VALUES ('w', 'l', 'Tides', 'Tides', 1, 1);
         INSERT INTO match_runs (id, user_id, state, apply_confident, created_at)
             VALUES ('r', 'u', 'looking', FALSE, 1);
         INSERT INTO match_items (run_id, work_id, position) VALUES ('r', 'w', 0);
         INSERT INTO match_pause (id, until) VALUES (1, 99);";

    async fn carries_on(db: &Db) -> anyhow::Result<()> {
        let run: (String, String, String, Option<String>) = query_as(
            "SELECT r.state, r.source, i.state, i.cover_ref
             FROM match_runs r JOIN match_items i ON i.run_id = r.id",
        )
        .fetch_one(&db.read)
        .await?;
        let expected = ("looking".into(), "openlibrary".into(), "waiting".into(), None);
        assert_eq!(run, expected);
        // Each source now rests by itself.
        query("INSERT INTO match_pause (source, until) VALUES ('dnb', 1), ('loc', 2)")
            .execute(&db.write)
            .await?;
        Ok(())
    }

    #[tokio::test]
    async fn upgrading_keeps_an_unfinished_lookup() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shelfphonic.db");
        let old = SqlitePool::connect_with(options(&path).create_if_missing(true)).await?;
        MIGRATOR.run_to(46, &old).await?;
        sqlx::raw_sql(UNFINISHED_LOOKUP).execute(&old).await?;
        old.close().await;

        let db = Db::open(&path).await?;
        carries_on(&db).await?;
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn upgrading_postgresql_keeps_an_unfinished_lookup() -> anyhow::Result<()> {
        use sqlx::Connection;
        let Ok(server) = std::env::var("SHELFPHONIC_TEST_DATABASE_URL") else { return Ok(()) };
        if server.is_empty() {
            return Ok(());
        }
        let name = format!("upgrade_{}", new_id().replace('-', ""));
        let mut admin = sqlx::PgConnection::connect(&server).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}"))).execute(&mut admin).await?;
        let (base, _) = server.rsplit_once('/').context("an address with a database")?;
        let url = format!("{base}/{name}");

        let old = sqlx::PgPool::connect(&url).await?;
        postgres::MIGRATOR.run_to(46, &old).await?;
        sqlx::raw_sql(UNFINISHED_LOOKUP).execute(&old).await?;
        old.close().await;

        let dir = tempfile::tempdir()?;
        let db = postgres::open(&url, dir.path()).await?;
        carries_on(&db).await?;
        db.close().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)")))
            .execute(&mut admin)
            .await?;
        Ok(())
    }
}
