//! That SQLite and PostgreSQL hold the same things and behave the same. Those that need a
//! PostgreSQL server pass without doing anything when none is named; see `support`.

use std::collections::BTreeMap;
use std::path::Path;

use axum::http::Method;
use serde_json::{Value, json};
use shelfphonic_server::db::{self, Db};
use sqlx::{Column, Connection, Row, SqliteConnection, ValueRef};

use crate::support::{Database, PASSWORD, Server, audio, config, epub};

/// Both databases must be changed together: a migration here has one there with its number.
/// PostgreSQL's first holds everything SQLite had by then.
#[test]
fn every_later_migration_is_written_for_both_databases() {
    let numbers = |folder: &str| -> Vec<i64> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder);
        let mut numbers: Vec<i64> = std::fs::read_dir(folder)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .map(|name| name.split('_').next().unwrap().parse().unwrap())
            .collect();
        numbers.sort_unstable();
        numbers
    };
    let (sqlite, postgres) = (numbers("migrations"), numbers("migrations-postgres"));
    let first = postgres[0];
    let since: Vec<i64> = sqlite.into_iter().filter(|&n| n >= first).collect();
    assert_eq!(since, postgres);
}

/// Every row of every table, as text, in no particular order. The search index is built
/// by each database for itself.
async fn contents(file: &Path) -> BTreeMap<String, Vec<String>> {
    let url = format!("sqlite://{}?mode=ro", file.display());
    let mut connection = SqliteConnection::connect(&url).await.unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
         AND name NOT LIKE 'works_fts%' AND name NOT IN ('works_terms', '_sqlx_migrations')",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let mut all = BTreeMap::new();
    for table in tables {
        let select = sqlx::AssertSqlSafe(format!("SELECT * FROM \"{table}\""));
        let rows = sqlx::query(select).fetch_all(&mut connection).await.unwrap();
        let mut rows: Vec<String> = rows
            .iter()
            .map(|row| {
                let mut values: Vec<String> = row
                    .columns()
                    .iter()
                    .map(|column| {
                        let at = column.ordinal();
                        let value = if row.try_get_raw(at).unwrap().is_null() {
                            "NULL".to_owned()
                        } else if let Ok(number) = row.try_get::<i64, _>(at) {
                            number.to_string()
                        } else if let Ok(number) = row.try_get::<f64, _>(at) {
                            number.to_string()
                        } else if let Ok(text) = row.try_get::<String, _>(at) {
                            format!("{text:?}")
                        } else {
                            format!("{:?}", row.get::<Vec<u8>, _>(at))
                        };
                        format!("{}={value}", column.name())
                    })
                    .collect();
                // The order of columns is not the same in both.
                values.sort();
                values.join(" ")
            })
            .collect();
        rows.sort();
        all.insert(table, rows);
    }
    all
}

/// A library with a book to hear and one to read, a second account and some of its traces.
async fn fill(server: &Server) {
    epub(&server.media("lib/Émile Zola/Germinal.epub"), "Germinal", "Émile Zola");
    audio(&server.media("lib/Ann/Tides/1.mp3"), 2, &[]);
    let library = server.library("Livres", "lib").await;
    server.user("Zoë", &[&library], false).await;
    let works = server.works("sort=title").await;
    let work = server.get(&format!("/works/{}", works[1]["id"].as_str().unwrap())).await.ok();
    let edition = work["editions"][0]["id"].as_str().unwrap();
    server.put(&format!("/editions/{edition}/progress"), json!({ "position_ms": 1000 })).await.ok();
    let body =
        json!({ "kind": "collection", "library_id": library, "name": "À lire", "edition_ids": [edition] });
    server.post("/lists", body).await.ok();
}

/// Rows waiting in each queue, written straight in so that nothing takes them up.
async fn queue_something(server: &Server) {
    for statement in [
        "INSERT INTO webhooks (id, name, url, secret, events, enabled, created_at)
         VALUES ('w', 'Hook', x'00ff', x'01', '[]', FALSE, 1)",
        "INSERT INTO webhook_deliveries (id, webhook_id, event, body, attempts, created_at)
         VALUES ('d', 'w', 'books.added', '{}', 2, 1)",
        "INSERT INTO outgoing_letters (id, kind, sealed, attempts, created_at, expires_at)
         VALUES ('l', 'password reset', x'000102', 1, 1, 2)",
        "INSERT INTO ereader_sends (id, user_id, edition_id, title, device, address, state,
                                    created_at, attempts, handed_over)
         SELECT 's', id, 'e', 'T', 'D', 'a@example.com', 'sending', 1, 2, TRUE FROM users
         WHERE username = 'admin'",
    ] {
        db::query(statement).execute(&server.inner.db.write).await.unwrap();
    }
}

/// What a person sees of it.
async fn seen(server: &Server, token: &str) -> Value {
    let mut all = Vec::new();
    for path in
        ["/works?sort=title", "/works?q=emile", "/works?q=germ", "/works?q=germinel", "/authors", "/lists"]
    {
        all.push(server.send(Method::GET, path, token, None).await.ok());
    }
    Value::Array(all)
}

#[tokio::test]
async fn both_databases_have_the_same_tables_and_columns() {
    let Some(database) = Database::create().await else { return };
    let data = tempfile::tempdir().unwrap();
    let sqlite = Db::open(&data.path().join("shelfphonic.db")).await.unwrap();
    let mut settings = config(data.path());
    settings.database_url = Some(database.url.clone());
    let postgres = Db::connect(&settings).await.unwrap();

    let ours = db::query_as::<(String, String)>(
        "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p
         WHERE m.type IN ('table', 'view') AND m.name NOT LIKE 'sqlite_%' AND m.name NOT LIKE 'works_fts%'
           AND m.name NOT IN ('works_terms', '_sqlx_migrations')",
    )
    .fetch_all(&sqlite.read)
    .await
    .unwrap();
    let theirs = db::query_as::<(String, String)>(
        "SELECT CAST(table_name AS text), CAST(column_name AS text) FROM information_schema.columns
         WHERE table_schema = current_schema() AND table_name NOT IN ('works_fts', 'works_terms', '_sqlx_migrations')",
    )
    .fetch_all(&postgres.read)
    .await
    .unwrap();
    let sorted = |mut columns: Vec<(String, String)>| {
        columns.sort();
        columns
    };
    assert_eq!(sorted(ours), sorted(theirs));
    sqlite.close().await;
    postgres.close().await;
}

#[tokio::test]
async fn an_installation_moves_to_postgresql_and_back_with_nothing_lost() {
    let Some(database) = Database::create().await else { return };
    let from = Server::on_sqlite().await;
    fill(&from).await;
    queue_something(&from).await;
    let before = seen(&from, &from.admin).await;
    let outside = tempfile::tempdir().unwrap();
    let original = outside.path().join("sqlite.db");
    from.inner.db.backup(&original).await.unwrap();

    // As `shelfphonic restore` does with a database URL set.
    db::restore_postgres(&original, &database.url, outside.path()).await.unwrap();
    let mut settings = config(outside.path());
    settings.database_url = Some(database.url.clone());
    let moved = Db::connect(&settings).await.unwrap();
    let again = outside.path().join("postgres.db");
    moved.backup(&again).await.unwrap();
    moved.close().await;
    let expected = contents(&original).await;
    assert!(expected["users"].len() == 2 && !expected["progress"].is_empty(), "{expected:?}");
    assert_eq!(contents(&again).await, expected);
    // What waits to be sent moves too.
    for table in ["outgoing_letters", "webhook_deliveries", "ereader_sends"] {
        assert_eq!(expected[table].len(), 1, "{table}");
    }

    // And back to SQLite.
    let back = outside.path().join("back.db");
    db::restore(&again, &back).await.unwrap();
    assert_eq!(contents(&back).await, expected);

    // A server on the moved database shows the same, to the same accounts.
    let server = Server::over(database, |_| {}).await;
    server.login("Zoë", PASSWORD).await.ok();
    let token = server.login("admin", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(seen(&server, &token).await, before);
    // New rows are numbered after the ones that came over.
    epub(&server.media("more/Nana.epub"), "Nana", "Émile Zola");
    let body = json!({ "name": "Plus", "paths": [server.media("more")] });
    let added = server.send(Method::POST, "/libraries", &token, Some(body)).await.ok();
    for _ in 0..200 {
        let found = server.send(Method::GET, "/works?q=nana", &token, None).await.ok();
        if found["total"] == 1 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("nothing was added to {added}");
}

#[tokio::test]
async fn restoring_over_a_used_database_keeps_what_it_held() {
    let Some(database) = Database::create().await else { return };
    let empty = Server::on_sqlite().await;
    let outside = tempfile::tempdir().unwrap();
    let backup = outside.path().join("backup.db");
    empty.inner.db.backup(&backup).await.unwrap();

    let data = tempfile::tempdir().unwrap();
    {
        let server = Server::over(database.clone(), |_| {}).await;
        let body = json!({ "username": "kept", "password": PASSWORD });
        server.send(Method::POST, "/setup", "", Some(body)).await.ok();
        server.inner.db.close().await;
    }
    db::restore_postgres(&backup, &database.url, data.path()).await.unwrap();
    let aside: Vec<_> = std::fs::read_dir(data.path())
        .unwrap()
        .map(|file| file.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with("shelfphonic.replaced-"))
        .collect();
    assert_eq!(aside.len(), 1);
    assert!(contents(&aside[0]).await["users"][0].contains("kept"));
}

/// PostgreSQL's text cannot hold NUL. Nothing may fail for it, and it may not make one name
/// into another.
#[tokio::test]
async fn text_with_a_nul_in_it_is_taken_by_either_database() {
    let server = Server::new().await;
    epub(&server.media("lib/a.epub"), "Emma", "Jane Austen");
    server.library("Books", "lib").await;
    let id = server.only_work().await["id"].as_str().unwrap().to_owned();
    let changed = server.patch(&format!("/works/{id}"), json!({ "description": "one\u{0}two" })).await;
    let description = changed.ok()["description"].as_str().unwrap().to_owned();
    let expected = if server.database_url().is_some() { "one\u{fffd}two" } else { "one\u{0}two" };
    assert_eq!(description, expected);
    server.login("ad\u{0}min", PASSWORD).await.fails(401, "bad_credentials");
}

/// PostgreSQL limits how large an index entry may be, and SQLite doesn't. Long names must
/// still be taken.
#[tokio::test]
async fn very_long_names_are_taken_by_either_database() {
    let server = Server::new().await;
    // Text that cannot be compressed to fit, far longer than any title, from a file's tags.
    let tag: String = (0..120).map(|_| db::new_id()).collect();
    audio(&server.media("lib/Ann/Long/1.mp3"), 1, &[("album", &tag), ("artist", &tag), ("genre", &tag)]);
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    // As long as an edit may make them, all of them at once.
    let long: String = (0..27).map(|_| db::new_id()).collect();
    let body = json!({ "title": long, "authors": [long], "genres": [long],
        "series": [{ "name": long, "sequence": "1" }] });
    server.patch(&format!("/works/{}", work["id"].as_str().unwrap()), body).await.ok();
}

/// Two processes, such as the server and a command run beside it, each have a writer of
/// their own. A count and the insert it allows must still not be overtaken.
#[tokio::test]
async fn writers_in_different_processes_take_turns() {
    let Some(database) = Database::create().await else { return };
    let data = tempfile::tempdir().unwrap();
    let mut settings = config(data.path());
    settings.database_url = Some(database.url.clone());
    let mut writers = Vec::new();
    for _ in 0..4 {
        writers.push(Db::connect(&settings).await.unwrap());
    }
    let folders = |db: &Db| {
        let db = db.clone();
        async move {
            for n in 0..5 {
                // Counted and then inserted in one transaction, with time for another between.
                let mut tx = db.write.begin().await.unwrap();
                let held: i64 =
                    db::query_scalar("SELECT COUNT(*) FROM added_folders").fetch_one(&mut *tx).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                if held < 7 {
                    db::query("INSERT INTO added_folders (path) VALUES (?)")
                        .bind(shelfphonic_server::db::new_id())
                        .execute(&mut *tx)
                        .await
                        .unwrap();
                }
                tx.commit().await.unwrap();
                // And in one statement, as limits on single rows are.
                db::query(
                    "INSERT INTO added_folders (path) SELECT ? WHERE (SELECT COUNT(*) FROM added_folders) < 7",
                )
                .bind(format!("{}-{n}", shelfphonic_server::db::new_id()))
                .execute(&db.write)
                .await
                .unwrap();
            }
        }
    };
    futures::future::join_all(writers.iter().map(folders)).await;
    let held: i64 =
        db::query_scalar("SELECT COUNT(*) FROM added_folders").fetch_one(&writers[0].read).await.unwrap();
    assert_eq!(held, 7);
    for writer in writers {
        writer.close().await;
    }
}
