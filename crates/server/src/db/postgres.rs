//! Opening, backing up and restoring a PostgreSQL database.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

use super::query::WRITER_LOCK;
use super::{Db, MIGRATOR as SQLITE, NEWER, Pool, copy, latest, now_ms, query_scalar};

pub(super) static MIGRATOR: Migrator = sqlx::migrate!("./migrations-postgres");

/// Every connection of a running server holds this shared, and a restore takes it alone.
const SERVER_LOCK: i64 = WRITER_LOCK + 1;

fn options(url: &str) -> anyhow::Result<PgConnectOptions> {
    // The address is never put in a message: it may hold the password.
    Ok(PgConnectOptions::from_str(url)
        .ok()
        .context("SHELFPHONIC_DATABASE_URL is not a PostgreSQL address")?
        .application_name("shelfphonic")
        .options([("client_min_messages", "warning")]))
}

const UNREACHABLE: &str = "cannot connect to the PostgreSQL database in SHELFPHONIC_DATABASE_URL";

async fn applied(pool: &PgPool) -> sqlx::Result<i64> {
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL").fetch_one(pool).await?;
    if !exists {
        return Ok(0);
    }
    sqlx::query_scalar("SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations").fetch_one(pool).await
}

/// The writer's own connection, which gives up waiting for the writer lock after as long as
/// SQLite waits for a busy database.
fn writer(options: &PgConnectOptions) -> PgConnectOptions {
    options.clone().options([("lock_timeout", "10s")])
}

fn held_by_servers(pool: PgPoolOptions) -> PgPoolOptions {
    pool.after_connect(|connection, _| {
        Box::pin(async move {
            sqlx::query("SELECT pg_advisory_lock_shared($1)").bind(SERVER_LOCK).execute(connection).await?;
            Ok(())
        })
    })
}

/// Opens the database, creating and migrating its tables as needed. One that holds data is
/// copied into the data folder before any migration changes it.
pub(super) async fn open(url: &str, data: &Path) -> anyhow::Result<Db> {
    let options = options(url)?;
    // One connection that stays, so that a running server always holds its lock.
    let write = held_by_servers(PgPoolOptions::new())
        .max_connections(1)
        .min_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(writer(&options))
        .await
        .context(UNREACHABLE)?;
    let found = applied(&write).await?;
    let latest = latest();
    ensure!(found <= latest, NEWER);
    let read = held_by_servers(PgPoolOptions::new())
        .max_connections(8)
        .connect_with(options.options([("default_transaction_read_only", "on")]))
        .await
        .context(UNREACHABLE)?;
    let db = Db {
        read: Pool::Postgres(read),
        write: Pool::PostgresWriter(write.clone()),
        data: Some(data.to_owned()),
    };
    if found > 0 && found < latest {
        let copy = data.join(format!("shelfphonic.before-migration-{latest}.db"));
        if !copy.exists() {
            super::publish(&copy, async |pending| export(&db.read, &pending, found).await).await?;
            tracing::info!(copy = %copy.display(), "saved the database before migrating");
        }
    }
    MIGRATOR.run(&write).await.context("database migration failed")?;
    Ok(db)
}

/// Writes a verified SQLite copy of the database, from one moment of it.
pub(super) async fn backup(source: &Pool, target: &Path) -> anyhow::Result<()> {
    let (Pool::Postgres(pool) | Pool::PostgresWriter(pool)) = source else {
        bail!("not a PostgreSQL database");
    };
    let version = applied(pool).await?;
    ensure!(version <= latest(), "backup verification failed: {NEWER}");
    super::publish(target, async |pending| export(source, &pending, version).await).await
}

/// Fills an empty file with a SQLite database of schema `version` holding everything.
async fn export(source: &Pool, file: &Path, version: i64) -> anyhow::Result<()> {
    let target = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(file)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Delete)
                .foreign_keys(true),
        )
        .await?;
    let written = async {
        SQLITE.run_to(version, &target).await?;
        let mut from = source.snapshot().await?;
        let mut to = Pool::Sqlite(target.clone()).begin().await?;
        copy::all(&mut from, &mut to).await?;
        to.commit().await?;
        anyhow::Ok(())
    }
    .await;
    // Closed either way, so that a file left unfinished can be removed.
    target.close().await;
    written
}

/// SQLite ignores the case of English letters only, PostgreSQL of all of them. Names that
/// would become one are named, to be changed before moving.
async fn check_names(source: &Pool) -> anyhow::Result<()> {
    for (what, sql) in [("users", "SELECT username FROM users"), ("libraries", "SELECT name FROM libraries")]
    {
        let names: Vec<String> = query_scalar(sql).fetch_all(source).await?;
        let mut seen = std::collections::HashMap::new();
        for name in names {
            if let Some(other) = seen.insert(name.to_lowercase(), name.clone()) {
                bail!(
                    "PostgreSQL takes the {what} \"{other}\" and \"{name}\" for the same name; \
                     rename one of them first"
                );
            }
        }
    }
    Ok(())
}

/// Replaces what is in the database with a verified backup, which may have come from either
/// engine. What was there is written to the data folder first. The server must be stopped.
pub async fn restore(backup: &Path, url: &str, data: &Path) -> anyhow::Result<()> {
    super::check(backup).await.context("the backup was not restored")?;
    std::fs::create_dir_all(data)?;
    // A backup from an older version is brought up to date on a copy, never in place.
    let work = tempfile::tempdir_in(data)?;
    let incoming = work.path().join("incoming.db");
    std::fs::copy(backup, &incoming)?;
    let source = Db::open(&incoming).await.context("the backup was not restored")?;

    let pool = PgPoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(writer(&options(url)?))
        .await
        .context(UNREACHABLE)?;
    let alone: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_lock($1)").bind(SERVER_LOCK).fetch_one(&pool).await?;
    ensure!(alone, "the database is in use; stop the server first");
    ensure!(applied(&pool).await? <= latest(), NEWER);
    MIGRATOR.run(&pool).await.context("database migration failed")?;

    let target = Pool::PostgresWriter(pool.clone());
    let used: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)").fetch_one(&pool).await?;
    if used {
        let aside = data.join(format!("shelfphonic.replaced-{}.db", now_ms()));
        self::backup(&target, &aside).await.context("could not keep the previous database")?;
        tracing::info!(path = %aside.display(), "kept the previous database");
    }
    check_names(&source.read).await.context("the backup was not restored")?;
    let mut from = source.read.snapshot().await?;
    let mut to = target.begin().await?;
    copy::all(&mut from, &mut to).await?;
    to.commit().await?;
    drop(from);
    source.close().await;
    pool.close().await;
    Ok(())
}
