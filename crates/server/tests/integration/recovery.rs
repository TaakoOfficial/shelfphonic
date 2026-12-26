use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use shelfphonic_server::db;

use crate::support::{Database, PASSWORD, Server, epub, m4b};

fn scheduled(config: &mut shelfphonic_server::config::Config) {
    config.backup_interval_hours = 24;
    config.backup_keep = 1;
    config.metrics_token = Some("scheduled-backup-tests".to_owned());
}

async fn wait_for_metric(server: &Server, metric: &str) {
    for _ in 0..200 {
        let reply = server.app(axum::http::Method::GET, "/metrics", "scheduled-backup-tests", None).await;
        let text = String::from_utf8(reply.bytes).unwrap();
        assert!(text.contains("shelfphonic_backup_interval_seconds 86400"));
        if text.lines().any(|l| l.starts_with(metric) && !l.ends_with(" 0")) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the backup worker did not report {metric}");
}

async fn wait_for_backup(server: &Server) -> Vec<PathBuf> {
    wait_for_metric(server, "shelfphonic_backup_last_success_timestamp_seconds ").await;
    std::fs::read_dir(server.data().join("backups")).unwrap().map(|e| e.unwrap().path()).collect()
}

#[test]
fn backup_settings_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = crate::support::config(dir.path());
    for (hours, keep, valid) in
        [(0, 7, true), (1, 1, true), (8760, 365, true), (8761, 7, false), (1, 0, false), (1, 366, false)]
    {
        config.backup_interval_hours = hours;
        config.backup_keep = keep;
        assert_eq!(config.validate().is_ok(), valid, "{hours} hours, {keep} snapshots");
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn backup_copies_need_a_folder_a_public_key_and_a_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let identity = age::pq::Identity::generate();
    let public = identity.to_public().to_string();
    // Keys made before the quantum-resistant kind still work.
    #[allow(deprecated)]
    let classic = age::x25519::Identity::generate().to_public().to_string();
    let private = age::secrecy::ExposeSecret::expose_secret(&identity.to_string()).to_owned();
    for (folder, key, hours, valid) in [
        (Some("x"), Some(public.as_str()), 24, true),
        (Some("x"), Some(classic.as_str()), 24, true),
        // As Compose passes variables that aren't set.
        (Some(""), Some(""), 0, true),
        (Some("x"), None, 24, false),
        // For the WebDAV folder, which is set up in the web interface.
        (None, Some(public.as_str()), 24, true),
        (None, Some(public.as_str()), 0, false),
        (Some("x"), Some(public.as_str()), 0, false),
        (Some("x"), Some("age1nonsense"), 24, false),
        (Some("x"), Some(private.as_str()), 24, false),
    ] {
        let mut config = crate::support::config(dir.path());
        config.backup_interval_hours = hours;
        config.backup_copy_dir = folder.map(str::to_owned);
        config.backup_recipient = key.map(str::to_owned);
        let result = config.validate();
        assert_eq!(result.is_ok(), valid, "{folder:?} {hours}");
        assert!(!format!("{result:?}").contains(&private), "a private key is never repeated");
    }
}

#[tokio::test]
async fn encrypted_copies_restore_and_wait_for_their_folder() {
    let server = Server::new().await;
    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().join("drive");
    let identity = age::pq::Identity::generate();
    let settings = |config: &mut shelfphonic_server::config::Config| {
        scheduled(config);
        config.backup_copy_dir = Some(folder.to_str().unwrap().to_owned());
        config.backup_recipient = Some(identity.to_public().to_string());
    };

    // A drive that isn't there is a failure, and the local snapshot is still taken.
    let server = server.restart(settings).await;
    wait_for_metric(&server, "shelfphonic_backup_failures_total ").await;
    let local = wait_for_backup(&server).await;
    assert!(!folder.exists());

    // Once it is, the next look copies the snapshot that was waiting and prunes older copies,
    // leaving anything else alone.
    std::fs::create_dir(&folder).unwrap();
    let old = format!("auto-1000000000000-{}.db.age", db::new_id());
    std::fs::write(folder.join(&old), b"old").unwrap();
    std::fs::write(folder.join("holiday.jpg"), b"mine").unwrap();
    let server = server.restart(settings).await;
    wait_for_metric(&server, "shelfphonic_backup_copy_last_success_timestamp_seconds ").await;
    let snapshot = local[0].file_name().unwrap().to_str().unwrap();
    let copy = format!("{snapshot}.age");
    // Retention follows publication, so give it a moment.
    for _ in 0..200 {
        if !folder.join(&old).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(names(&folder), [copy.clone(), "holiday.jpg".to_owned()]);

    let encrypted = std::fs::read(folder.join(&copy)).unwrap();
    assert!(encrypted.starts_with(b"age-encryption.org/v1\n"));
    assert!(!encrypted.windows(15).any(|w| w == b"SQLite format 3"));
    let decryptor = age::Decryptor::new(&encrypted[..]).unwrap();
    let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity)).unwrap();
    let restored = outside.path().join("restored.db");
    std::io::copy(&mut reader, &mut std::fs::File::create(&restored).unwrap()).unwrap();
    db::check(&restored).await.unwrap();
    assert_eq!(std::fs::read(&restored).unwrap(), std::fs::read(&local[0]).unwrap());
}

#[test]
fn backup_uploads_need_the_whole_bucket_and_a_public_key() {
    let dir = tempfile::tempdir().unwrap();
    let public = age::pq::Identity::generate().to_public().to_string();
    let all = ["https://s3.example.com", "safe", "me", "very-secret"];
    let lan = ["http://192.168.1.5:9000", "safe", "me", "very-secret"];
    for (s3, recipient, allowed, valid) in [
        (all, true, "", true),
        // As Compose passes variables that aren't set.
        (["", "", "", ""], false, "", true),
        (["https://s3.example.com", "safe", "me", ""], true, "", false),
        (["https://s3.example.com", "", "", ""], true, "", false),
        (all, false, "", false),
        (["https://s3.example.com", "Not A Bucket", "me", "very-secret"], true, "", false),
        // A server at home has to be allowed, as for a library.
        (lan, true, "", false),
        (lan, true, "192.168.1.5", true),
    ] {
        let mut config = crate::support::config(dir.path());
        config.backup_interval_hours = 24;
        config.backup_keep = 7;
        config.outbound_allow = vec![allowed.to_owned()];
        let [endpoint, bucket, access, secret] = s3.map(|v| Some(v.to_owned()));
        config.backup_s3_endpoint = endpoint;
        config.backup_s3_bucket = bucket;
        config.backup_s3_access_key = access;
        config.backup_s3_secret_key = secret;
        config.backup_recipient = recipient.then(|| public.clone());
        let result = config.validate();
        assert_eq!(result.is_ok(), valid, "{s3:?} {recipient} {allowed}: {result:?}");
        assert!(!format!("{result:?}").contains("very-secret"));
    }
}

#[tokio::test]
async fn scheduled_snapshots_survive_restarts_and_rotate_only_their_own_files() {
    let server = Server::new().await;
    let dir = server.data().join("backups");
    assert!(!dir.exists());
    let server = server.restart(scheduled).await;
    let first = wait_for_backup(&server).await;
    assert_eq!(first.len(), 1);
    db::check(&first[0]).await.unwrap();
    let server = server.restart(scheduled).await;
    assert_eq!(wait_for_backup(&server).await, first);

    // Age the first snapshot past the interval. A future clock must not prevent a new copy.
    let old = dir.join(format!("auto-1000000000000-{}.db", db::new_id()));
    std::fs::rename(&first[0], &old).unwrap();
    let others = [
        dir.join("manual.db"),
        dir.join("auto-1000000000000-mine.db"),
        dir.join("shelfphonic.before-migration-20.db"),
        dir.join(format!("auto-9999999999999-{}.db", db::new_id())),
    ];
    for path in &others {
        std::fs::write(path, b"leave this alone").unwrap();
    }
    let server = server.restart(scheduled).await;
    let copies = wait_for_backup(&server).await;
    assert!(!old.exists());
    for path in &others {
        assert_eq!(std::fs::read(path).unwrap(), b"leave this alone");
    }
    let rotated: Vec<_> = copies.into_iter().filter(|p| !others.contains(p)).collect();
    assert_eq!(rotated.len(), 1);
    db::check(&rotated[0]).await.unwrap();

    // Damage the newest copy. Restart should replace it immediately even though it is fresh.
    std::fs::write(&rotated[0], b"broken").unwrap();
    let server = server.restart(scheduled).await;
    let copies = wait_for_backup(&server).await;
    let repaired = copies.iter().find(|p| !others.contains(p) && !rotated.contains(p)).unwrap();
    db::check(repaired).await.unwrap();
}

#[tokio::test]
async fn a_failed_backup_never_publishes_or_replaces_a_file() {
    let server = Server::new().await;
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("previous.db");
    server.inner.db.backup(&existing).await.unwrap();
    assert!(server.inner.db.backup(&existing).await.is_err());
    // Make the snapshot fail the same version check used by restore.
    db::query("UPDATE _sqlx_migrations SET version = 9999 WHERE version = (SELECT max(version) FROM _sqlx_migrations)")
        .execute(&server.inner.db.write).await.unwrap();
    let error = server.inner.db.backup(&dir.path().join("bad.db")).await.unwrap_err();
    assert!(error.to_string().contains("verification"), "{error}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    db::check(&existing).await.unwrap();
}

#[tokio::test]
async fn a_failed_scheduled_check_keeps_the_last_good_backup() {
    let server = Server::new().await;
    let dir = server.data().join("backups");
    std::fs::create_dir(&dir).unwrap();
    let old = dir.join(format!("auto-1000000000000-{}.db", db::new_id()));
    server.inner.db.backup(&old).await.unwrap();
    // A broken reference in the disposable source must fail the snapshot's foreign key check.
    if server.inner.db.is_postgres() {
        // Constraints are only set aside by a superuser, as the test server's user is.
        let mut tx = server.inner.db.write.begin().await.unwrap();
        for statement in [
            "SET LOCAL session_replication_role = replica",
            "INSERT INTO user_libraries (user_id, library_id) VALUES ('missing', 'missing')",
        ] {
            db::query(statement).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
    } else {
        for statement in [
            "PRAGMA foreign_keys = OFF",
            "INSERT INTO user_libraries (user_id, library_id) VALUES ('missing', 'missing')",
            "PRAGMA foreign_keys = ON",
        ] {
            db::query(statement).execute(&server.inner.db.write).await.unwrap();
        }
    }
    let server = server.restart(scheduled).await;
    wait_for_metric(&server, "shelfphonic_backup_failures_total ").await;
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    db::check(&old).await.unwrap();
}

#[tokio::test]
async fn an_unusable_backup_folder_does_not_stop_the_server() {
    let server = Server::new().await;
    let path = server.data().join("backups");
    std::fs::write(&path, b"not a directory").unwrap();
    let server = server.restart(scheduled).await;
    wait_for_metric(&server, "shelfphonic_backup_failures_total ").await;
    assert!(server.works("").await.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), b"not a directory");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    // A directory at a scheduled name must never be removed or opened as a database.
    let folder = path.join(format!("auto-1000000000000-{}.db", db::new_id()));
    std::fs::create_dir(&folder).unwrap();
    let server = server.restart(scheduled).await;
    wait_for_backup(&server).await;
    assert!(folder.is_dir());
    assert!(server.works("").await.is_empty());
}

#[tokio::test]
async fn an_unreachable_folder_changes_nothing() {
    let server = Server::new().await;
    epub(&server.media("lib/A/a.epub"), "A", "Ann");
    let library = server.library("Books", "lib").await;

    std::fs::rename(server.media("lib"), server.media("unplugged")).unwrap();
    let job = server.scan(&library).await;
    assert_eq!(job["state"], "failed");
    assert_eq!(server.works("available=true").await.len(), 1);
    let libraries = server.get("/libraries").await.ok();
    assert_eq!(libraries[0]["locations"][0]["status"], "offline");

    let file = server.only_work().await["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();
    server.get(&format!("/files/{file}/content")).await.fails(503, "storage_unavailable");

    // An empty mount point is what a disconnected share usually looks like.
    std::fs::create_dir(server.media("lib")).unwrap();
    let job = server.scan(&library).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(server.works("available=true").await.len(), 1);

    std::fs::remove_dir(server.media("lib")).unwrap();
    std::fs::rename(server.media("unplugged"), server.media("lib")).unwrap();
    let job = server.scan(&library).await;
    assert_eq!((&job["state"], &job["progress"]["unchanged"]), (&json!("completed"), &json!(1)));
}

#[tokio::test]
async fn deleted_books_are_kept_until_someone_forgets_them() {
    let server = Server::new().await;
    epub(&server.media("lib/A/a.epub"), "A", "Ann");
    epub(&server.media("lib/B/b.epub"), "B", "Bob");
    let library = server.library("Books", "lib").await;
    std::fs::remove_dir_all(server.media("lib/B")).unwrap();
    assert_eq!(server.scan(&library).await["progress"]["missing"], 1);
    let gone = server.works("available=false").await;
    assert_eq!((gone.len(), &gone[0]["title"]), (1, &json!("B")));

    // It comes back as the same book.
    epub(&server.media("lib/B/b.epub"), "B", "Bob");
    server.scan(&library).await;
    assert_eq!(server.works("available=true").await.len(), 2);
    assert!(server.works("q=B").await.iter().any(|w| w["id"] == gone[0]["id"]));

    std::fs::remove_dir_all(server.media("lib/A")).unwrap();
    std::fs::remove_dir_all(server.media("lib/B")).unwrap();
    assert_eq!(server.scan(&library).await["state"], "failed");
    let job = server.scan_with(&library, json!({ "allow_empty": true })).await;
    assert_eq!((&job["state"], &job["progress"]["missing"]), (&json!("completed"), &json!(2)));
    let purged = server.delete(&format!("/libraries/{library}/missing")).await.ok();
    assert_eq!(purged["removed_editions"], 2);
    assert_eq!(server.works("").await.len(), 0);
    assert_eq!(server.get("/authors").await.ok(), json!([]));
}

#[tokio::test]
async fn an_interrupted_scan_finishes_after_a_restart() {
    let server = Server::new().await;
    for n in 0..30 {
        epub(&server.media(&format!("lib/{n}/{n}.epub")), &format!("Book {n}"), "Ann");
    }
    let body = json!({ "name": "Books", "paths": [server.media("lib")] });
    server.post("/libraries", body).await.ok();
    let job = server.jobs().await[0]["id"].as_str().unwrap().to_owned();
    // Simulates a crash: the row still says "running" and no worker remembers it.
    let server = server.restart(|_| {}).await;
    server.inner.jobs.shutdown().await;
    db::query("UPDATE jobs SET state = 'running', finished_at = NULL")
        .execute(&server.inner.db.write)
        .await
        .unwrap();
    let server = server.restart(|_| {}).await;
    assert_eq!(server.wait_for_job(&job).await["state"], "completed");
    assert_eq!(server.works("page_size=100").await.len(), 30);
}

#[tokio::test]
async fn scans_can_be_paused_resumed_and_cancelled() {
    let server = Server::new().await;
    for n in 0..60 {
        epub(&server.media(&format!("lib/{n}/{n}.epub")), &format!("Book {n}"), "Ann");
    }
    let body = json!({ "name": "Books", "paths": [server.media("lib")] });
    let library = server.post("/libraries", body).await.ok()["id"].as_str().unwrap().to_owned();
    let id = server.jobs().await[0]["id"].as_str().unwrap().to_owned();
    server.post(&format!("/jobs/{id}/pause"), json!({})).await.ok();
    let paused = server.wait_for_job(&id).await;
    assert_eq!(paused["state"], "paused", "{paused}");
    let again = server.post(&format!("/libraries/{library}/scan"), json!({})).await.ok();
    assert_eq!(again["id"], id.as_str(), "a library has one unfinished scan");
    server.post(&format!("/jobs/{id}/resume"), json!({})).await.ok();
    assert_eq!(server.wait_for_job(&id).await["state"], "completed");
    assert_eq!(server.works("page_size=100").await.len(), 60);

    let id =
        server.post(&format!("/libraries/{library}/scan"), json!({ "full": true })).await.ok()["id"].clone();
    let id = id.as_str().unwrap();
    server.post(&format!("/jobs/{id}/cancel"), json!({})).await.ok();
    assert_eq!(server.wait_for_job(id).await["state"], "cancelled");
}

#[tokio::test]
async fn a_backup_restores_into_a_working_server() {
    let server = Server::new().await;
    epub(&server.media("lib/a.epub"), "Precious", "Ann");
    server.library("Books", "lib").await;
    let outside = tempfile::tempdir().unwrap();
    let copy = outside.path().join("backup.db");
    server.inner.db.backup(&copy).await.unwrap();
    db::check(&copy).await.unwrap();

    let elsewhere = tempfile::tempdir().unwrap();
    let restored = if let Some(url) = server.database_url() {
        let busy = db::restore_postgres(&copy, url, elsewhere.path()).await.unwrap_err();
        assert!(busy.to_string().contains("in use"), "{busy}");

        let database = Database::create().await.unwrap();
        db::restore_postgres(&copy, &database.url, elsewhere.path()).await.unwrap();
        Server::over(database, |c| c.data_dir = elsewhere.path().to_owned()).await
    } else {
        let database = server.data().join("shelfphonic.db");
        let busy = db::restore(&copy, &database).await.unwrap_err();
        assert!(busy.to_string().contains("in use"), "{busy}");

        let target = elsewhere.path().join("shelfphonic.db");
        db::restore(&copy, &target).await.unwrap();
        Server::fresh(|c| c.data_dir = elsewhere.path().to_owned()).await
    };
    let token = restored.login("admin", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let found = restored.send(axum::http::Method::GET, "/works?q=precious", &token, None).await.ok();
    assert_eq!(found["total"], 1, "search still works after VACUUM renumbered rows");
}

#[tokio::test]
async fn a_full_scan_brings_back_lost_covers() {
    let server = Server::new().await;
    m4b(&server.media("lib/book.m4b"));
    let library = server.library("Books", "lib").await;
    let cover = format!("/works/{}/cover", server.only_work().await["id"].as_str().unwrap());
    // As after restoring a backup onto an empty data folder.
    std::fs::remove_dir_all(server.data().join("covers")).unwrap();
    assert_eq!(server.get(&cover).await.status, 404);
    server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(server.get(&cover).await.status, 200);
}

#[tokio::test]
async fn damaged_or_foreign_files_are_not_restored() {
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("junk.db");
    std::fs::write(&junk, b"SQLite format 3\0 but not really").unwrap();
    assert!(db::restore(&junk, &dir.path().join("live.db")).await.is_err());
    assert!(db::check(Path::new("does-not-exist.db")).await.is_err());
    assert!(!dir.path().join("live.db").exists());
}
