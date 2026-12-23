use std::path::Path;

use serde_json::json;
use shelfphonic_server::db;

use crate::support::{PASSWORD, Server, epub, m4b};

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
    sqlx::query("UPDATE jobs SET state = 'running', finished_at = NULL")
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

    let database = server.data().join("shelfphonic.db");
    let busy = db::restore(&copy, &database).await.unwrap_err();
    assert!(busy.to_string().contains("in use"), "{busy}");

    let elsewhere = tempfile::tempdir().unwrap();
    let target = elsewhere.path().join("shelfphonic.db");
    db::restore(&copy, &target).await.unwrap();
    let restored = Server::fresh(|c| c.data_dir = elsewhere.path().to_owned()).await;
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
