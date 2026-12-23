use std::time::Duration;

use axum::http::Method;
use serde_json::json;

use super::support::{PASSWORD, Server, audio};

/// A server that watches its folders, with one book in one library.
async fn watching() -> (Server, String) {
    let mut server = Server::fresh(|config| config.watch_delay = 1).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    audio(&server.media("lib/Ann Author/One/1.mp3"), 1, &[]);
    let library = server.library("Books", "lib").await;
    (server, library)
}

async fn until(server: &Server, what: &str, books: impl Fn(&[serde_json::Value]) -> bool) {
    for _ in 0..600 {
        if books(&server.works("sort=title").await) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what} was not noticed");
}

/// Waits until no scan has started for a while.
async fn quiet(server: &Server) -> usize {
    let mut seen = server.jobs().await.len();
    loop {
        tokio::time::sleep(Duration::from_secs(4)).await;
        let now = server.jobs().await.len();
        if now == seen {
            return now;
        }
        seen = now;
    }
}

#[tokio::test]
async fn scans_what_changes_and_nothing_else() {
    let (server, _) = watching().await;
    let settled = quiet(&server).await;

    // Reading the books and writing hidden files are not changes.
    std::fs::read(server.media("lib/Ann Author/One/1.mp3")).unwrap();
    std::fs::write(server.media("lib/Ann Author/.partial"), b"x").unwrap();
    assert_eq!(quiet(&server).await, settled);

    audio(&server.media("lib/Bo Writer/Two/1.mp3"), 1, &[]);
    until(&server, "a new book", |books| books.len() == 2).await;

    std::fs::remove_dir_all(server.media("lib/Bo Writer")).unwrap();
    until(&server, "a removed book", |books| books.iter().any(|b| b["available"] == false)).await;
}

#[tokio::test]
async fn catches_up_when_a_folder_returns() {
    let (server, _) = watching().await;
    quiet(&server).await;
    std::fs::rename(server.media("lib"), server.media("away")).unwrap();
    quiet(&server).await;
    // Gone is not the same as emptied: nothing is marked missing.
    assert_eq!(server.works("").await[0]["available"], true);

    audio(&server.media("away/Bo Writer/Two/1.mp3"), 1, &[]);
    std::fs::rename(server.media("away"), server.media("lib")).unwrap();
    until(&server, "a book added while away", |books| books.len() == 2).await;
}

#[tokio::test]
async fn follows_a_folder_swapped_for_another() {
    let (server, _) = watching().await;
    quiet(&server).await;
    audio(&server.media("next/Ann Author/One/1.mp3"), 1, &[]);
    audio(&server.media("next/Bo Writer/Two/1.mp3"), 1, &[]);
    std::fs::rename(server.media("lib"), server.media("old")).unwrap();
    std::fs::rename(server.media("next"), server.media("lib")).unwrap();
    until(&server, "the other folder", |books| books.len() == 2).await;

    quiet(&server).await;
    audio(&server.media("lib/Cy Poet/Three/1.mp3"), 1, &[]);
    until(&server, "a book added after the swap", |books| books.len() == 3).await;
}
