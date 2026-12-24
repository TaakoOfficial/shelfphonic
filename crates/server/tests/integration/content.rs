//! Adding free books, against stand-ins for the sources on this computer.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::support::{Server, audio, epub, png};

const CATALOG: &str = "Text#,Type,Issued,Title,Language,Authors,Subjects,LoCC,Bookshelves\n\
11,Text,2008-06-27,\"Alice's Adventures\nin Wonderland\",en,\"Carroll, Lewis, 1832-1898; Tenniel, John [Illustrator]\",,,\n\
12,Text,2008-06-27,Through the Looking-Glass,en,\"Carroll, Lewis, 1832-1898\",,,\n\
20,Sound,2008-06-27,A recording,en,\"Carroll, Lewis\",,,\n\
84,Text,1993-10-01,Frankenstein,en,\"Shelley, Mary Wollstonecraft, 1797-1851\",,,\n";

#[derive(Default)]
struct Behaviour {
    /// Every request: the path and query, and the `User-Agent`.
    asked: Vec<(String, String)>,
    /// Answer everything with "too many requests".
    limited: bool,
    /// What `/cache/epub/84/...` answers with instead of a book.
    web_page: bool,
    redirect_to: Option<String>,
    delay: Duration,
}

#[derive(Clone)]
struct StandIn {
    behaviour: Arc<Mutex<Behaviour>>,
    address: String,
    book: Arc<Vec<u8>>,
    track: Arc<Vec<u8>>,
}

impl StandIn {
    fn asked(&self) -> Vec<String> {
        self.behaviour.lock().unwrap().asked.iter().map(|a| a.0.clone()).collect()
    }

    fn change(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut self.behaviour.lock().unwrap());
    }
}

async fn answer(State(stand_in): State<StandIn>, request: HttpRequest) -> Response {
    let asked = request.uri().to_string();
    let path = request.uri().path().to_owned();
    let agent = request.headers().get(header::USER_AGENT).map_or("", |v| v.to_str().unwrap()).to_owned();
    assert!(request.headers().get(header::COOKIE).is_none());
    assert!(request.headers().get(header::AUTHORIZATION).is_none());
    let (limited, web_page, redirect_to, delay) = {
        let mut behaviour = stand_in.behaviour.lock().unwrap();
        behaviour.asked.push((asked.clone(), agent));
        (behaviour.limited, behaviour.web_page, behaviour.redirect_to.clone(), behaviour.delay)
    };
    if limited {
        return (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "120")]).into_response();
    }
    let here = &stand_in.address;
    match path.as_str() {
        "/cache/epub/feeds/pg_catalog.csv" => CATALOG.into_response(),
        // The newest form is missing, so the next is taken.
        "/cache/epub/11/pg11-images.epub" | "/cache/epub/12/pg12.epub" => {
            tokio::time::sleep(delay).await;
            stand_in.book.to_vec().into_response()
        }
        "/cache/epub/84/pg84-images-3.epub" if web_page => {
            ([(header::CONTENT_TYPE, "text/html")], "<html>Sorry</html>").into_response()
        }
        "/cache/epub/84/pg84-images-3.epub" => match redirect_to {
            Some(to) => (StatusCode::FOUND, [(header::LOCATION, to)]).into_response(),
            None => vec![0u8; 2 * 1024 * 1024].into_response(),
        },
        "/feeds/atom/new-releases" => format!(
            r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom"><title>Newest</title>
               <entry><id>https://standardebooks.org/ebooks/jane-austen/emma</id><title>Emma</title>
               <author><name>Jane Austen</name></author><summary>A match.</summary>
               <link href="{here}/se/emma.epub?source=feed" rel="enclosure" type="application/epub+zip"/>
               </entry></feed>"#
        )
        .into_response(),
        "/se/emma.epub" => stand_in.book.to_vec().into_response(),
        "/api/feed/audiobooks" if asked.contains("title=%5Enothing") => {
            (StatusCode::NOT_FOUND, r#"{"error":"Audiobooks could not be found"}"#).into_response()
        }
        "/api/feed/audiobooks" => axum::Json(json!({ "books": [{
            "id": "52", "title": "Letters of Two Brides", "language": "English", "totaltime": "0:00:02",
            "url_librivox": "https://librivox.org/letters/",
            "coverart_jpg": format!("{here}/cover.jpg"),
            "authors": [{ "first_name": "Honoré de", "last_name": "Balzac" }],
            "sections": [
                { "section_number": "1", "title": "Letter 1: ../x", "listen_url": format!("{here}/mp3/1.mp3") },
                { "section_number": "2", "title": "Letter 2", "listen_url": format!("{here}/mp3/2.mp3") },
            ],
        }]}))
        .into_response(),
        "/mp3/1.mp3" | "/mp3/2.mp3" => stand_in.track.to_vec().into_response(),
        "/cover.jpg" => {
            let mut jpeg = std::io::Cursor::new(Vec::new());
            let picture = image::load_from_memory(&png(400, 400)).unwrap().to_rgb8();
            picture.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
            jpeg.into_inner().into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn stand_in() -> StandIn {
    let made = tempfile::tempdir().unwrap();
    let book = made.path().join("book.epub");
    epub(&book, "Alice's Adventures in Wonderland", "Lewis Carroll");
    let track = made.path().join("track.mp3");
    audio(&track, 1, &[("album", "Letters of Two Brides"), ("artist", "Honoré de Balzac")]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stand_in = StandIn {
        behaviour: Arc::default(),
        address: format!("http://{}", listener.local_addr().unwrap()),
        book: Arc::new(std::fs::read(book).unwrap()),
        track: Arc::new(std::fs::read(track).unwrap()),
    };
    let router = Router::new().fallback(answer).with_state(stand_in.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    stand_in
}

/// A server with one library that holds one book, pointed at a stand-in.
async fn server() -> (Server, StandIn, String) {
    let stand_in = stand_in().await;
    let address = stand_in.address.clone();
    let server = Server::new()
        .await
        .restart(|c| {
            c.outbound_allow = vec!["127.0.0.1".into()];
            c.gutenberg_mirror_url = address.clone();
            c.standard_ebooks_url = address.clone();
            c.librivox_url = address.clone();
            c.content_max_book_mb = 1;
        })
        .await;
    epub(&server.media("books/Mary Shelley/Mine.epub"), "Mine", "Mary Shelley");
    let library = server.library("Books", "books").await;
    (server, stand_in, library)
}

async fn turn_on(server: &Server, source: &str) {
    let reply = server.put(&format!("/content/providers/{source}"), json!({ "enabled": true })).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
}

async fn choose(server: &Server, library: &str, folder: &Path) -> crate::support::Reply {
    server.put(&format!("/content/destinations/{library}"), json!({ "folder": folder })).await
}

/// A server with the source on and books going into a folder of the library.
async fn ready(source: &str) -> (Server, StandIn, String) {
    let (server, stand_in, library) = server().await;
    turn_on(&server, source).await;
    let folder = server.media("books");
    assert_eq!(choose(&server, &library, &folder).await.status, StatusCode::NO_CONTENT);
    (server, stand_in, library)
}

async fn add(server: &Server, source: &str, item: &str, library: &str) -> crate::support::Reply {
    let body = json!({ "provider": source, "item_id": item, "library_id": library });
    server.post("/content/downloads", body).await
}

/// Waits until a download has ended.
async fn ended(server: &Server, id: &str) -> Value {
    for _ in 0..2400 {
        let all = server.get("/content/downloads").await.ok();
        let found = all.as_array().unwrap().iter().find(|d| d["id"] == id).unwrap().clone();
        if !matches!(found["state"].as_str(), Some("queued" | "downloading")) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the download did not end");
}

async fn wait_for_works(server: &Server, count: usize) -> Vec<Value> {
    for _ in 0..1200 {
        let works = server.works("sort=title").await;
        if works.len() == count {
            return works;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the books were not found: {:#?}", server.works("").await);
}

/// Every file and folder below, relative and sorted.
fn tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, at: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(at).unwrap().map(Result::unwrap) {
            found.push(entry.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            if entry.file_type().unwrap().is_dir() {
                walk(root, &entry.path(), found);
            }
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    found.sort();
    found
}

#[tokio::test]
async fn nothing_is_asked_of_anyone_until_an_administrator_allows_it() {
    let (server, stand_in, library) = server().await;
    let sources = server.get("/content/providers").await.ok();
    assert_eq!(sources.as_array().unwrap().len(), 3);
    assert!(sources.as_array().unwrap().iter().all(|s| s["enabled"] == false), "{sources}");
    server.get("/content/providers/gutenberg/search").await.fails(409, "source_off");
    add(&server, "gutenberg", "11", &library).await.fails(409, "source_off");
    server.get("/content/providers/elsewhere/search").await.fails(404, "source_not_found");

    // An ordinary account may do none of it until it is allowed to.
    let reader = server.user("reader", &[&library], true).await;
    for path in ["/content/providers", "/content/destinations", "/content/downloads"] {
        server.send(Method::GET, path, &reader, None).await.fails(403, "forbidden");
    }
    let change = json!({ "enabled": true });
    server
        .send(Method::PUT, "/content/providers/gutenberg", &reader, Some(change))
        .await
        .fails(403, "forbidden");
    assert_eq!(stand_in.asked(), Vec::<String>::new());

    turn_on(&server, "gutenberg").await;
    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    server.patch(&format!("/users/{id}"), json!({ "can_add_books": true })).await.ok();
    let seen = server.send(Method::GET, "/content/providers", &reader, None).await.ok();
    // Sources that are off are not theirs to know of, and nor are folders.
    assert_eq!(seen.as_array().unwrap().len(), 1, "{seen}");
    let folders = server.send(Method::GET, "/content/destinations", &reader, None).await.ok();
    assert_eq!(folders, json!([]));
    let body = json!({ "provider": "gutenberg", "item_id": "11", "library_id": library });
    server.send(Method::POST, "/content/downloads", &reader, Some(body)).await.fails(409, "no_folder");
    server
        .send(
            Method::PUT,
            &format!("/content/destinations/{library}"),
            &reader,
            Some(json!({ "folder": null })),
        )
        .await
        .fails(403, "forbidden");
    // A library they can't see is not there for them.
    let other = server.library("Other", "other").await;
    let body = json!({ "provider": "gutenberg", "item_id": "11", "library_id": other });
    server
        .send(Method::POST, "/content/downloads", &reader, Some(body))
        .await
        .fails(404, "library_not_found");
}

#[tokio::test]
async fn the_folder_must_belong_to_that_library_alone() {
    let (server, _, library) = server().await;
    let other = server.library("Other", "other").await;
    std::fs::create_dir_all(server.media("books/added")).unwrap();
    std::fs::create_dir_all(server.media("separate")).unwrap();

    choose(&server, &library, &server.media("other")).await.fails(409, "folder_shared");
    choose(&server, &library, &server.media("")).await.fails(409, "folder_shared");
    choose(&server, &library, &server.media("nowhere")).await.fails(422, "folder_unreadable");
    choose(&server, &library, &server.data().join("covers")).await.fails(422, "folder_holds_data");
    choose(&server, "missing", &server.media("separate")).await.fails(404, "library_not_found");

    let folders = |libraries: Value| {
        let found =
            libraries.as_array().unwrap().iter().find(|l| l["id"] == library.as_str()).unwrap().clone();
        found["locations"].as_array().unwrap().len()
    };
    // One inside the library's own folder is used as it is.
    assert_eq!(choose(&server, &library, &server.media("books/added")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(folders(server.get("/libraries").await.ok()), 1);
    // A separate one becomes one of the library's folders, so that scans see what is put there.
    assert_eq!(choose(&server, &library, &server.media("separate")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(folders(server.get("/libraries").await.ok()), 2);
    let chosen = server.get("/content/destinations").await.ok();
    let chosen = chosen.as_array().unwrap();
    let mine = chosen.iter().find(|d| d["library_id"] == library.as_str()).unwrap();
    assert!(mine["folder"].as_str().unwrap().ends_with("separate"), "{mine}");
    assert!(chosen.iter().any(|d| d["library_id"] == other.as_str() && d["ready"] == false));
}

#[tokio::test]
async fn adds_an_ebook_from_the_mirror_without_touching_what_was_there() {
    let (server, stand_in, library) = ready("gutenberg").await;
    let mine = server.media("books/Mary Shelley/Mine.epub");
    let before = std::fs::read(&mine).unwrap();

    let found = server.get("/content/providers/gutenberg/search?q=carroll%20wonderland").await.ok();
    assert_eq!(found["has_more"], false);
    assert_eq!(found["items"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found["items"][0]["title"], "Alice's Adventures in Wonderland");
    assert_eq!(found["items"][0]["authors"], json!(["Lewis Carroll"]));
    // Browsing has the newest first, and no recordings.
    let all = server.get("/content/providers/gutenberg/search").await.ok();
    let ids: Vec<&str> = all["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["84", "12", "11"]);

    add(&server, "gutenberg", "20", &library).await.fails(404, "content_not_found");
    add(&server, "gutenberg", "../11", &library).await.fails(404, "content_not_found");
    add(&server, "gutenberg", "011", &library).await.fails(404, "content_not_found");
    let id = add(&server, "gutenberg", "11", &library).await.ok()["id"].as_str().unwrap().to_owned();
    let done = ended(&server, &id).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["files_done"], 1);
    assert_eq!(done["bytes"], stand_in.book.len());

    assert_eq!(
        tree(&server.media("books")),
        [
            "Lewis Carroll",
            "Lewis Carroll/Alice's Adventures in Wonderland (Project Gutenberg 11)",
            "Lewis Carroll/Alice's Adventures in Wonderland (Project Gutenberg 11)/Alice's Adventures in Wonderland.epub",
            "Mary Shelley",
            "Mary Shelley/Mine.epub",
        ]
    );
    assert_eq!(std::fs::read(&mine).unwrap(), before);
    let works = wait_for_works(&server, 2).await;
    assert_eq!(works[0]["title"], "Alice's Adventures in Wonderland");

    add(&server, "gutenberg", "11", &library).await.fails(409, "already_added");
    // The catalogue was asked for once, and nothing names anyone.
    let asked = stand_in.behaviour.lock().unwrap().asked.clone();
    assert_eq!(asked.iter().filter(|a| a.0.ends_with("pg_catalog.csv")).count(), 1, "{asked:?}");
    let agent = format!("Shelfphonic/{}", env!("CARGO_PKG_VERSION"));
    assert!(asked.iter().all(|a| a.1 == agent && !a.0.contains("admin")), "{asked:?}");

    // Taking it off the list leaves the book.
    assert_eq!(server.delete(&format!("/content/downloads/{id}")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(server.get("/content/downloads").await.ok(), json!([]));
    assert_eq!(server.works("").await.len(), 2);
}

#[tokio::test]
async fn adds_an_audiobook_with_its_cover() {
    let (server, stand_in, library) = ready("librivox").await;
    let none = server.get("/content/providers/librivox/search?q=nothing&by=title").await.ok();
    assert_eq!(none["items"], json!([]));
    let found = server.get("/content/providers/librivox/search?q=Balzac&by=author").await.ok();
    assert_eq!(found["items"][0]["id"], "52", "{found}");
    assert_eq!(found["items"][0]["detail"], "Runs 0:00:02");
    assert!(stand_in.asked().iter().any(|a| a.contains("author=Balzac") && a.contains("limit=21")));

    let id = add(&server, "librivox", "52", &library).await.ok()["id"].as_str().unwrap().to_owned();
    let done = ended(&server, &id).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!((done["files_done"].clone(), done["files_total"].clone()), (json!(3), json!(3)));
    let folder = "Honoré de Balzac/Letters of Two Brides (LibriVox 52)";
    assert_eq!(
        tree(&server.media("books").join(folder)),
        ["01 - Letter 1 .. x.mp3", "02 - Letter 2.mp3", "cover.jpg"]
    );
    let works = wait_for_works(&server, 2).await;
    assert!(works.iter().any(|w| w["title"] == "Letters of Two Brides"), "{works:#?}");
}

#[tokio::test]
async fn adds_one_of_the_newest_standard_ebooks() {
    let (server, _, library) = ready("standard_ebooks").await;
    let found = server.get("/content/providers/standard_ebooks/search").await.ok();
    assert_eq!(found["items"][0]["id"], "jane-austen/emma", "{found}");
    assert_eq!(found["items"][0]["page_url"], "https://standardebooks.org/ebooks/jane-austen/emma");
    add(&server, "standard_ebooks", "jane-austen/persuasion", &library).await.fails(404, "content_not_found");
    let id = add(&server, "standard_ebooks", "jane-austen/emma", &library).await.ok()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(ended(&server, &id).await["state"], "done");
    assert!(server.media("books/Jane Austen/Emma (Standard Ebooks)/Emma.epub").is_file());
}

#[tokio::test]
async fn a_download_that_goes_wrong_says_why_and_leaves_nothing() {
    let (server, stand_in, library) = ready("gutenberg").await;
    let before = tree(&server.media("books"));
    let attempt = async |expected: &str| {
        let id = add(&server, "gutenberg", "84", &library).await.ok()["id"].as_str().unwrap().to_owned();
        let failed = ended(&server, &id).await;
        assert_eq!(failed["state"], "failed", "{failed}");
        let error = failed["error"].as_str().unwrap();
        assert!(error.contains(expected), "{error}");
        assert_eq!(tree(&server.media("books")), before);
    };

    // Two megabytes, where one is allowed.
    attempt("larger than this server accepts").await;
    stand_in.change(|b| b.web_page = true);
    attempt("web page").await;
    stand_in.change(|b| {
        b.web_page = false;
        b.redirect_to = Some("http://127.0.0.2:9/book.epub".into());
    });
    attempt("can't be used").await;

    // A folder of that name that someone else made is left alone.
    stand_in.change(|b| b.redirect_to = None);
    let taken = server.media("books/Mary Wollstonecraft Shelley/Frankenstein (Project Gutenberg 84)");
    std::fs::create_dir_all(&taken).unwrap();
    add(&server, "gutenberg", "84", &library).await.fails(409, "already_added");
    assert_eq!(tree(&taken), Vec::<String>::new());
}

#[tokio::test]
async fn waits_when_the_source_says_to() {
    let (server, stand_in, _) = ready("standard_ebooks").await;
    stand_in.change(|b| b.limited = true);
    let search = "/content/providers/standard_ebooks/search";
    let reply = server.get(search).await;
    assert!(String::from_utf8_lossy(&reply.bytes).contains("2 minutes"));
    reply.fails(503, "content_limited");
    let asked = stand_in.asked().len();
    stand_in.change(|b| b.limited = false);
    // It is left alone until then.
    server.get(search).await.fails(503, "content_limited");
    assert_eq!(stand_in.asked().len(), asked);
}

#[tokio::test]
async fn a_download_can_be_cancelled() {
    let (server, stand_in, library) = ready("gutenberg").await;
    stand_in.change(|b| b.delay = Duration::from_secs(3));
    let first = add(&server, "gutenberg", "11", &library).await.ok()["id"].as_str().unwrap().to_owned();
    let second = add(&server, "gutenberg", "12", &library).await.ok()["id"].as_str().unwrap().to_owned();
    add(&server, "gutenberg", "12", &library).await.fails(409, "already_added");
    assert_eq!(server.delete(&format!("/content/downloads/{second}")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(ended(&server, &first).await["state"], "done");
    assert_eq!(ended(&server, &second).await["state"], "cancelled");
    assert!(!stand_in.asked().iter().any(|a| a.contains("/12/")), "{:?}", stand_in.asked());
}

#[tokio::test]
async fn a_queued_book_is_not_fetched_for_someone_who_may_no_longer_add_it() {
    let (server, stand_in, library) = ready("gutenberg").await;
    let reader = server.user("reader", &[&library], true).await;
    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    server.patch(&format!("/users/{id}"), json!({ "can_add_books": true })).await.ok();
    stand_in.change(|b| b.delay = Duration::from_secs(2));
    let first = add(&server, "gutenberg", "11", &library).await.ok()["id"].as_str().unwrap().to_owned();
    let body = json!({ "provider": "gutenberg", "item_id": "12", "library_id": library });
    let theirs = server.send(Method::POST, "/content/downloads", &reader, Some(body)).await.ok();
    // They see their own only, and may not clear other people's.
    let listed = server.send(Method::GET, "/content/downloads", &reader, None).await.ok();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    server
        .send(Method::DELETE, &format!("/content/downloads/{first}"), &reader, None)
        .await
        .fails(404, "download_not_found");
    server.patch(&format!("/users/{id}"), json!({ "can_add_books": false })).await.ok();

    let refused = ended(&server, theirs["id"].as_str().unwrap()).await;
    assert_eq!(refused["state"], "failed", "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("may no longer"), "{refused}");
    assert!(!stand_in.asked().iter().any(|a| a.contains("/12/")));
}
