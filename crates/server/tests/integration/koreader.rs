//! KOReader progress sync, as its published client speaks it. No device has been tried.

use shelfphonic_server::db;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use md5::{Digest, Md5};
use serde_json::{Value, json};

use crate::reading::readable_epub;
use crate::support::{PASSWORD, Reply, Server, png};

fn md5_hex(data: &[u8]) -> String {
    Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The request as KOReader makes it: the username, and the MD5 of what was typed.
struct Device<'a> {
    server: &'a Server,
    user: &'a str,
    key: String,
}

impl Device<'_> {
    async fn send(&self, method: Method, path: &str, body: Option<String>) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/kosync{path}"))
            .header("accept", "application/vnd.koreader.v1+json");
        if !self.key.is_empty() {
            request = request.header("x-auth-user", self.user).header("x-auth-key", &self.key);
        }
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        self.server.raw(request.body(body.map_or_else(Body::empty, Body::from)).unwrap()).await
    }

    async fn push(&self, document: &str, progress: &str, percentage: f64) -> Reply {
        let body = json!({ "document": document, "progress": progress, "percentage": percentage,
                           "device": "Reader One", "device_id": "A1" });
        self.send(Method::PUT, "/syncs/progress", Some(body.to_string())).await
    }

    async fn pull(&self, document: &str) -> Value {
        self.send(Method::GET, &format!("/syncs/progress/{document}"), None).await.ok()
    }
}

async fn password(server: &Server, token: &str, purpose: &str) -> (String, String) {
    let body = json!({ "name": "Reader", "purpose": purpose, "current_password": PASSWORD });
    let made = server.send(Method::POST, "/auth/app-passwords", token, Some(body)).await.ok();
    assert_eq!(made["purpose"], purpose);
    (made["id"].as_str().unwrap().to_owned(), made["password"].as_str().unwrap().to_owned())
}

async fn device<'a>(server: &'a Server, user: &'a str, token: &str) -> Device<'a> {
    let (_, secret) = password(server, token, "koreader").await;
    Device { server, user, key: md5_hex(secret.as_bytes()) }
}

fn comic(server: &Server, path: &str) {
    let path = server.media(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for name in ["1.png", "2.png", "3.png", "4.png"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, &png(20, 30)).unwrap();
    }
    zip.finish().unwrap();
}

struct Book {
    edition: String,
    /// KOReader's binary identifier. These files are under 1024 bytes, or sampled below.
    digest: String,
}

/// What KOReader computes: 1024 bytes at 0, 1024, 4096 and so on, while the file lasts.
fn partial_md5(data: &[u8]) -> String {
    let mut hasher = Md5::new();
    for start in std::iter::once(0).chain((0..=10).map(|i| 1024usize << (2 * i))) {
        if start >= data.len() {
            break;
        }
        hasher.update(&data[start..data.len().min(start + 1024)]);
    }
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

async fn book(server: &Server, title: &str, file: &str) -> Book {
    let id = server.works(&format!("q={title}")).await[0]["id"].as_str().unwrap().to_owned();
    let work = server.get(&format!("/works/{id}")).await.ok();
    let edition = work["editions"][0]["id"].as_str().unwrap().to_owned();
    Book { edition, digest: partial_md5(&std::fs::read(server.media(file)).unwrap()) }
}

async fn library() -> (Server, String, Book, Book, Book) {
    let server = Server::new().await;
    readable_epub(&server.media("lib/Words/Words.epub"));
    comic(&server, "lib/Pictures/Pictures.cbz");
    // Long enough to be sampled more than once.
    std::fs::create_dir_all(server.media("lib/Paper")).unwrap();
    let pdf: Vec<u8> = b"%PDF-1.4 ".iter().copied().chain((0..20_000u32).map(|n| (n % 251) as u8)).collect();
    std::fs::write(server.media("lib/Paper/Paper.pdf"), pdf).unwrap();
    let library = server.library("Books", "lib").await;
    let words = book(&server, "Words", "lib/Words/Words.epub").await;
    let pictures = book(&server, "Pictures", "lib/Pictures/Pictures.cbz").await;
    let paper = book(&server, "Paper", "lib/Paper/Paper.pdf").await;
    (server, library, words, pictures, paper)
}

async fn reading(server: &Server, edition: &str) -> Value {
    server.get(&format!("/editions/{edition}/reading")).await.ok()
}

async fn web_reads(server: &Server, edition: &str, location: &str, fraction: f64) {
    // A later millisecond than whatever a device just sent.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let body = json!({ "location": location, "fraction": fraction });
    server.put(&format!("/editions/{edition}/reading"), body).await.ok();
}

/// Books are identified in the background once somebody has a KOReader password.
async fn identified(server: &Server, files: i64) {
    for _ in 0..1200 {
        let count: i64 = db::query_scalar("SELECT COUNT(*) FROM koreader_files")
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap();
        if count >= files {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the books were not identified");
}

#[tokio::test]
async fn it_is_off_until_a_password_is_made_and_that_password_opens_nothing_else() {
    let server = Server::new().await;
    let nobody = Device { server: &server, user: "admin", key: String::new() };
    let refused = nobody.send(Method::GET, "/users/auth", None).await;
    assert_eq!((refused.status, &refused.json()["code"]), (StatusCode::UNAUTHORIZED, &json!(2001)));
    nobody.push("abc", "1", 0.5).await;
    // Neither the account password nor one for the catalogue will do.
    let (_, opds) = password(&server, &server.admin, "opds").await;
    for secret in [PASSWORD, opds.as_str(), &opds.replace('-', "")] {
        let device = Device { server: &server, user: "admin", key: md5_hex(secret.as_bytes()) };
        assert_eq!(device.send(Method::GET, "/users/auth", None).await.status, 401);
    }
    // No account is made from a device, and the refusal says what to do.
    let body = json!({ "username": "new", "password": md5_hex(b"x") }).to_string();
    let refused = nobody.send(Method::POST, "/users/create", Some(body)).await;
    assert_eq!(refused.status, 402);
    assert!(refused.json()["message"].as_str().unwrap().contains("Settings, Reading apps"));
    assert_eq!(nobody.send(Method::GET, "/nothing", None).await.json()["code"], 2000);

    let (_, secret) = password(&server, &server.admin, "koreader").await;
    assert!(secret.len() == 16 && !secret.contains('-'), "{secret}");
    let device = Device { server: &server, user: "Admin", key: md5_hex(secret.as_bytes()) };
    assert_eq!(device.send(Method::GET, "/users/auth", None).await.ok(), json!({ "authorized": "OK" }));
    assert_eq!(device.pull("abc123").await, json!({}));
    let basic = format!(
        "Basic {}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("admin:{secret}"))
    );
    let request = Request::get("/opds").header("authorization", basic).body(Body::empty()).unwrap();
    assert_eq!(server.raw(request).await.status, 401);
}

#[tokio::test]
async fn places_go_both_ways_and_the_newest_wins() {
    let (server, _, words, pictures, paper) = library().await;
    let device = device(&server, "admin", &server.admin).await;
    identified(&server, 3).await;

    // Pages mean the same on both sides.
    for book in [&pictures, &paper] {
        let sent = device.push(&book.digest, "2", 0.5).await.ok();
        assert_eq!(sent["document"], book.digest.as_str());
        let here = reading(&server, &book.edition).await;
        assert_eq!(
            (&here["location"], &here["fraction"], &here["finished"]),
            (&json!("2"), &json!(0.5), &json!(false))
        );
        let own = device.pull(&book.digest).await;
        assert_eq!(
            (&own["device"], &own["device_id"], &own["progress"]),
            (&json!("Reader One"), &json!("A1"), &json!("2"))
        );
        assert_eq!(own["timestamp"], sent["timestamp"]);

        web_reads(&server, &book.edition, "3", 0.75).await;
        let theirs = device.pull(&book.digest).await;
        assert_eq!((&theirs["progress"], &theirs["percentage"]), (&json!("3"), &json!(0.75)));
        assert_eq!(theirs["device"], "Shelfphonic web");

        // Closing a book without reading sends the same place again, which is not news.
        device.push(&book.digest, "2", 0.5).await.ok();
        assert_eq!(reading(&server, &book.edition).await["location"], "3");
        // Reading on is.
        device.push(&book.digest, "4", 1.0).await.ok();
        let here = reading(&server, &book.edition).await;
        assert_eq!((&here["location"], &here["finished"]), (&json!("4"), &json!(true)));
    }

    // In an EPUB the chapter carries over, and the rest is how far through the book.
    let xpointer = "/body/DocFragment[2]/body/h1/text().1";
    device.push(&words.digest, xpointer, 0.625).await.ok();
    assert_eq!(reading(&server, &words.edition).await["location"], "1:~0.6250");
    assert_eq!(device.pull(&words.digest).await["progress"], xpointer);
    web_reads(&server, &words.edition, "0:3", 0.25).await;
    let theirs = device.pull(&words.digest).await;
    // No position KOReader could follow, so it goes by the percentage.
    assert_eq!((&theirs["progress"], &theirs["percentage"]), (&json!(""), &json!(0.25)));

    // Forgetting the place means devices are not told of it, and repeats don't bring it back.
    server.delete(&format!("/editions/{}/reading", words.edition)).await;
    assert_eq!(device.pull(&words.digest).await, json!({}));
    device.push(&words.digest, xpointer, 0.625).await.ok();
    assert_eq!(reading(&server, &words.edition).await, Value::Null);
}

#[tokio::test]
async fn an_app_can_rewind_to_page_one_and_koreader_can_replace_its_epub_place() {
    let (server, _, words, pictures, _) = library().await;
    let device = device(&server, "admin", &server.admin).await;
    identified(&server, 3).await;

    device.push(&pictures.digest, "3", 0.75).await.ok();
    let path = format!("/api/me/progress/{}", pictures.edition);
    let rewind = json!({"ebookLocation": "1", "ebookProgress": 0});
    assert_eq!(server.app(Method::PATCH, &path, &server.admin, Some(rewind)).await.status, 200);
    let pulled = device.pull(&pictures.digest).await;
    assert_eq!((&pulled["progress"], &pulled["percentage"]), (&json!("1"), &json!(0.0)));
    assert_eq!(pulled["device"], "Shelfphonic app");

    let path = format!("/api/me/progress/{}", words.edition);
    let place = json!({"ebookLocation": "epubcfi(/6/2!/4/2/1:2)", "ebookProgress": 0.3});
    assert_eq!(server.app(Method::PATCH, &path, &server.admin, Some(place)).await.status, 200);
    let pulled = device.pull(&words.digest).await;
    assert_eq!((&pulled["progress"], &pulled["percentage"]), (&json!(""), &json!(0.3)));
    device.push(&words.digest, "/body/DocFragment[2]/body/h1/text().1", 0.625).await.ok();
    let seen = server.app(Method::GET, &path, &server.admin, None).await.ok();
    assert_eq!((&seen["ebookLocation"], &seen["ebookProgress"]), (&Value::Null, &json!(0.625)));
}

#[tokio::test]
async fn a_file_name_counts_when_it_means_one_book_and_late_books_catch_up() {
    let server = Server::new().await;
    let device = device(&server, "admin", &server.admin).await;
    comic(&server, "lib/Early/Early.cbz");
    let content = partial_md5(&std::fs::read(server.media("lib/Early/Early.cbz")).unwrap());
    // Reported before the server has the book.
    device.push(&content, "3", 0.75).await.ok();
    server.library("Books", "lib").await;
    let early = book(&server, "Early", "lib/Early/Early.cbz").await;
    for attempt in 0.. {
        // Asking about an unknown document makes the server look again.
        device.pull("0000").await;
        if reading(&server, &early.edition).await["location"] == "3" {
            break;
        }
        assert!(attempt < 1200, "the book did not catch up");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // KOReader can be told to go by the file's name instead.
    device.push(&md5_hex(b"Early.cbz"), "2", 0.5).await.ok();
    assert_eq!(reading(&server, &early.edition).await["location"], "2");
}

#[tokio::test]
async fn people_only_reach_books_and_places_that_are_theirs() {
    let (server, library, _, pictures, _) = library().await;
    // No download permission is needed to keep one's place.
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], false).await;
    let body = json!({ "name": "x", "current_password": PASSWORD });
    server.send(Method::POST, "/auth/app-passwords", &reader, Some(body)).await.fails(403, "forbidden");
    let mine = device(&server, "reader", &reader).await;
    let theirs = device(&server, "outsider", &outsider).await;
    identified(&server, 3).await;

    mine.push(&pictures.digest, "2", 0.5).await.ok();
    assert_eq!(theirs.pull(&pictures.digest).await, json!({}));
    // Outside their libraries it is just a document: kept for their devices, linked to nothing.
    theirs.push(&pictures.digest, "3", 0.75).await.ok();
    assert_eq!(theirs.pull(&pictures.digest).await["progress"], "3");
    let linked: i64 = db::query_scalar(
        "SELECT COUNT(*) FROM reading r JOIN users u ON u.id = r.user_id WHERE u.username = 'outsider'",
    )
    .fetch_one(&server.inner.db.read)
    .await
    .unwrap();
    assert_eq!(linked, 0);
    assert_eq!(mine.pull(&pictures.digest).await["progress"], "2");
    // A name is not enough: the password must be that person's.
    let posing = Device { server: &server, user: "reader", key: theirs.key.clone() };
    assert_eq!(posing.send(Method::GET, "/users/auth", None).await.status, 401);
}

#[tokio::test]
async fn hostile_requests_are_bounded() {
    let server = Server::new().await;
    let device = device(&server, "admin", &server.admin).await;
    let long = "a".repeat(65);
    for document in ["", "a-b", "a:b", long.as_str()] {
        assert_eq!(device.push(document, "1", 0.5).await.status, 403, "{document}");
    }
    assert_eq!(device.push("abc", &"x".repeat(1001), 0.5).await.status, 403);
    assert_eq!(device.push("abc", "1", 1.5).await.status, 403);
    assert_eq!(device.send(Method::PUT, "/syncs/progress", Some("not json".into())).await.status, 403);
    assert_eq!(device.push("abc", &"x".repeat(20_000), 0.5).await.status, 413);
    // One password can only ask so much in a minute.
    let mut refused = 0;
    for _ in 0..130 {
        if device.send(Method::GET, "/users/auth", None).await.status == 429 {
            refused += 1;
        }
    }
    assert!((10..=20).contains(&refused), "{refused}");

    // Wrong passwords are limited like other sign-ins, and the web app is not locked.
    let guess = Device { server: &server, user: "admin", key: md5_hex(b"guess") };
    for _ in 0..10 {
        assert_eq!(guess.send(Method::GET, "/users/auth", None).await.status, 401);
    }
    assert_eq!(guess.send(Method::GET, "/users/auth", None).await.status, 429);
    server.login("admin", PASSWORD).await.ok();
}

#[tokio::test]
async fn revoking_and_resetting_stop_a_device() {
    let server = Server::new().await;
    let token = server.user("reader", &[], false).await;
    let stopped =
        async |device: &Device<'_>| device.send(Method::GET, "/users/auth", None).await.status == 401;

    let (id, secret) = password(&server, &token, "koreader").await;
    let mine = Device { server: &server, user: "reader", key: md5_hex(secret.as_bytes()) };
    assert!(!stopped(&mine).await);
    server.send(Method::DELETE, &format!("/auth/app-passwords/{id}"), &token, None).await;
    assert!(stopped(&mine).await);

    let next = device(&server, "reader", &token).await;
    let body = json!({ "current_password": PASSWORD, "new_password": "another long password" });
    assert_eq!(server.send(Method::POST, "/auth/password", &token, Some(body)).await.status, 204);
    assert!(stopped(&next).await);
}
